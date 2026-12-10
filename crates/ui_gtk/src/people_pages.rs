// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The People pages: everyone, then the unnamed groups to name; a
//! person's photos and faces; an unnamed group's faces. A group's "Is
//! this X?" is answered on its page or from its card's menu (a secondary
//! click) in the overview. A page's actions,
//! those on the selected faces included, live in the header
//! ([`PersonPage::header_items`], [`GroupPage::header_items`]), not in the
//! page.
//!
//! Every correction goes through [`PeopleContext::change`]: it is stored
//! as the user's own fact, which no scan undoes, and its future completes
//! once stored. The pages stay usable meanwhile, which matters while the
//! face scanner holds the database (issue #56); the header's spinner shows
//! changes waiting to be stored. The pages read again when the source says
//! People changed.

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    rc::Rc,
    time::Instant,
};

use gtk::{gdk, gio, glib, prelude::*};

use crate::{
    face_avatar::FaceAvatar,
    header_actions::{self, HeaderItem, linked},
    main_window::Page,
    name_chooser::{self, Choice},
    notifications::{Job, Notifications},
    people_source::{
        FaceInfo, FaceRef, Group, GroupId, PeopleChange, PeopleOverview, PeopleSource, Person,
        PersonId, ScanStatus,
    },
    sidebar::Sidebar,
    source::{ItemId, LibrarySource, LocalFuture, TimelineItem},
    timeline_view::{DEFAULT_TILE_SIZE, TimelineView},
};

/// A card's face, in the overview.
const CARD_FACE: i32 = 128;
/// A face in a grid of faces, with the thumbnail slider at its default.
const GRID_FACE: i32 = 96;
/// The same, with the slider at its smallest.
const GRID_FACE_MIN: i32 = 64;

/// The faces' size in a grid of faces for the thumbnail slider at
/// `tile_size`: from [`GRID_FACE_MIN`] at the slider's smallest, through
/// [`GRID_FACE`] at its default, to 200 at its largest, within the
/// 256-pixel crops.
pub fn grid_face(tile_size: f64) -> i32 {
    let (smallest, default) = (crate::header::TILE_SIZE_MIN, f64::from(DEFAULT_TILE_SIZE));
    let rate = f64::from(GRID_FACE - GRID_FACE_MIN) / (default - smallest);
    (f64::from(GRID_FACE_MIN) + (tile_size - smallest) * rate).round() as i32
}

/// "1 photo", "2 photos".
pub fn count(value: u64, one: &str, many: &str) -> String {
    format!("{value} {}", if value == 1 { one } else { many })
}

/// The scan's progress, as a sentence.
pub fn scan_text(status: &ScanStatus) -> Option<String> {
    match status {
        // Nothing to scan: at most a drawn face to recognise.
        ScanStatus::Off | ScanStatus::Done | ScanStatus::Scanning { total: 0, .. } => None,
        ScanStatus::Scanning {
            scanned,
            total,
            paused: false,
        } => Some(format!(
            "Looking for faces locally: {scanned} of {total} photos done."
        )),
        ScanStatus::Scanning {
            scanned,
            total,
            paused: true,
        } => Some(format!(
            "Paused on battery: {scanned} of {total} photos done locally."
        )),
        ScanStatus::Failed(error) => Some(format!("The face scan stopped: {error}")),
    }
}

/// What a change is, for the profile.
fn change_name(change: &PeopleChange) -> &'static str {
    match change {
        PeopleChange::Name { .. } => "name",
        PeopleChange::Assign { .. } => "assign",
        PeopleChange::Reject { .. } => "reject",
        PeopleChange::NotAFace(_) => "not a face",
        PeopleChange::Ignore(_) => "ignore",
        PeopleChange::Restore(_) => "restore",
        PeopleChange::Merge { .. } => "merge",
        PeopleChange::Rename { .. } => "rename",
        PeopleChange::Hide { .. } => "hide",
        PeopleChange::MainFace { .. } => "main face",
        PeopleChange::Draw { .. } => "draw",
    }
}

/// Goes to a page.
type Navigate = Box<dyn Fn(Page)>;

/// Opens a photo, among others, in the viewer's faces mode.
type OpenPhotos = Box<dyn Fn(Vec<ItemId>, ItemId)>;

/// What the People pages share.
pub struct PeopleContext {
    pub source: Rc<dyn PeopleSource>,
    pub notifications: Notifications,
    /// The header's spinner, shown while changes wait to be stored.
    pending: gtk::Spinner,
    pending_count: Cell<u32>,
    /// The last overview read.
    pub overview: RefCell<PeopleOverview>,
    navigate: RefCell<Option<Navigate>>,
    open_photos: RefCell<Option<OpenPhotos>>,
}

impl PeopleContext {
    pub fn new(
        source: Rc<dyn PeopleSource>,
        notifications: Notifications,
        pending: gtk::Spinner,
    ) -> Rc<Self> {
        Rc::new(Self {
            source,
            notifications,
            pending,
            pending_count: Cell::new(0),
            overview: RefCell::default(),
            navigate: RefCell::default(),
            open_photos: RefCell::default(),
        })
    }

    pub fn set_navigate(&self, navigate: impl Fn(Page) + 'static) {
        self.navigate.replace(Some(Box::new(navigate)));
    }

    pub fn set_open_photos(&self, open: impl Fn(Vec<ItemId>, ItemId) + 'static) {
        self.open_photos.replace(Some(Box::new(open)));
    }

    /// Shows the faces in the photo `item`, in the viewer, which moves on
    /// through `photos`.
    pub fn open_photo(&self, photos: Vec<ItemId>, item: ItemId) {
        if let Some(open) = self.open_photos.borrow().as_ref() {
            open(photos, item);
        }
    }

    pub fn go(&self, page: Page) {
        if let Some(navigate) = self.navigate.borrow().as_ref() {
            navigate(page);
        }
    }

    pub fn name_of(&self, person: PersonId) -> String {
        self.overview
            .borrow()
            .person(person)
            .map_or_else(|| "this person".to_owned(), |person| person.name.clone())
    }

    /// Everyone but `except`, by name.
    pub fn people_but(&self, except: Option<PersonId>) -> Vec<Person> {
        let mut people: Vec<Person> = self
            .overview
            .borrow()
            .people
            .iter()
            .filter(|person| Some(person.id) != except)
            .cloned()
            .collect();
        people.sort_by_key(|person| person.name.to_lowercase());
        people
    }

    /// Stores `change`, then tells the user `done`, or the error, and
    /// calls `after` with whether it was stored.
    pub fn change(
        self: &Rc<Self>,
        change: PeopleChange,
        done: String,
        after: impl FnOnce(bool) + 'static,
    ) {
        let name = change_name(&change);
        glister_profiler::profile!("people: {name} requested");
        let started = Instant::now();
        let stored = self.source.change(change);
        self.set_pending(1);
        let context = Rc::clone(self);
        glib::spawn_future_local(async move {
            let result = stored.await;
            context.set_pending(-1);
            glister_profiler::profile!(
                "people: {name} stored after {:.1}ms",
                started.elapsed().as_secs_f64() * 1000.0
            );
            match &result {
                Ok(()) => context.notifications.show(&done),
                Err(error) => context.notifications.show(error),
            }
            after(result.is_ok());
        });
    }

    /// Assigns `faces` to the chosen person, or names them as a new one.
    pub fn assign(self: &Rc<Self>, faces: Vec<FaceInfo>, choice: Choice<PersonId>) {
        let ids = faces.iter().map(|face| face.face.id).collect();
        match choice {
            Choice::Existing(person) => {
                let done = format!("{} {}.", faces_text(faces.len()), self.name_of(person));
                self.change(PeopleChange::Assign { faces: ids, person }, done, |_| {});
            }
            Choice::New(name) => {
                let done = format!("Named {name}.");
                self.change(PeopleChange::Name { faces: ids, name }, done, |_| {});
            }
        }
    }

    /// Answers "Is this `person`?" for `faces`: they are, or they are not.
    pub fn answer(self: &Rc<Self>, faces: Vec<FaceInfo>, person: PersonId, yes: bool) {
        if yes {
            self.assign(faces, Choice::Existing(person));
        } else {
            let done = format!("Not {}.", self.name_of(person));
            self.change(
                PeopleChange::Reject {
                    faces: ids(&faces),
                    person,
                },
                done,
                |_| {},
            );
        }
    }

    /// Answers "Is this `person`?" for the faces of `group`, read first,
    /// while the group still asks it: a scan may have changed it since.
    fn answer_group(self: &Rc<Self>, group: GroupId, person: PersonId, yes: bool) {
        if self.suggestion(group) != Some(person) {
            self.notifications
                .show("The group changed since: look at it again.");
            return;
        }
        let faces = self.source.group_faces(group);
        let context = Rc::clone(self);
        glib::spawn_future_local(async move {
            match faces.await {
                Ok(faces) if !faces.is_empty() => context.answer(faces, person, yes),
                Ok(_) => {}
                Err(error) => context.notifications.show(&error),
            }
        });
    }

    /// The person suggested for `group` in the last overview, if any.
    fn suggestion(&self, group: GroupId) -> Option<PersonId> {
        self.overview
            .borrow()
            .groups
            .iter()
            .find(|candidate| candidate.id == group)?
            .suggestion
    }

    fn set_pending(&self, delta: i32) {
        let count = self.pending_count.get().saturating_add_signed(delta);
        self.pending_count.set(count);
        self.pending.set_visible(count > 0);
        self.pending.set_spinning(count > 0);
    }
}

/// "This face is", "These 3 faces are".
fn faces_text(count: usize) -> String {
    if count == 1 {
        "This face is".to_owned()
    } else {
        format!("These {count} faces are")
    }
}

fn heading(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class("people-heading");
    label.set_xalign(0.0);
    label
}

fn flow_box() -> gtk::FlowBox {
    let flow = gtk::FlowBox::new();
    flow.set_selection_mode(gtk::SelectionMode::None);
    flow.set_homogeneous(true);
    flow.set_max_children_per_line(24);
    flow.set_column_spacing(12);
    flow.set_row_spacing(12);
    flow.set_valign(gtk::Align::Start);
    flow
}

/// An action in the header.
fn action_button(label: &str) -> gtk::Button {
    gtk::Button::with_label(label)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum CardKey {
    Person(PersonId),
    Group(GroupId),
}

/// A person or a group in the overview: their face, a name and a count.
struct Card {
    button: gtk::Button,
    avatar: FaceAvatar,
    title: gtk::Label,
    subtitle: gtk::Label,
}

impl Card {
    fn new(context: &Rc<PeopleContext>, key: CardKey) -> Self {
        let avatar = FaceAvatar::new(CARD_FACE);
        let title = gtk::Label::new(None);
        title.add_css_class("card-title");
        title.set_ellipsize(gtk::pango::EllipsizeMode::End);
        title.set_max_width_chars(14);
        let subtitle = gtk::Label::new(None);
        subtitle.add_css_class("card-subtitle");
        let content = gtk::Box::new(gtk::Orientation::Vertical, 4);
        content.append(&avatar);
        content.append(&title);
        content.append(&subtitle);
        let button = gtk::Button::new();
        button.add_css_class("flat");
        button.add_css_class("person-card");
        button.set_child(Some(&content));
        if let CardKey::Group(group) = key {
            // "Is this X?" answered from the overview too, as in the
            // group's page.
            let answers = gtk::GestureClick::new();
            answers.set_button(gdk::BUTTON_SECONDARY);
            let (weak, card) = (Rc::downgrade(context), button.downgrade());
            answers.connect_pressed(move |gesture, _, _, _| {
                if let (Some(context), Some(card)) = (weak.upgrade(), card.upgrade())
                    && let Some(person) = context.suggestion(group)
                {
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                    show_answers(&context, &card, group, person);
                }
            });
            button.add_controller(answers);
        }
        let context = Rc::downgrade(context);
        button.connect_clicked(move |_| {
            if let Some(context) = context.upgrade() {
                context.go(match key {
                    CardKey::Person(person) => Page::Person(person),
                    CardKey::Group(group) => Page::Group(group),
                });
            }
        });
        Self {
            button,
            avatar,
            title,
            subtitle,
        }
    }

    /// Takes the card out of the flow box holding it, to put it in again,
    /// without the menu it may hold.
    fn detach(&self) {
        let mut child = self.button.first_child();
        while let Some(current) = child {
            child = current.next_sibling();
            if current.is::<gtk::PopoverMenu>() {
                current.unparent();
            }
        }
        if let Some(child) = self.button.parent().and_downcast::<gtk::FlowBoxChild>() {
            child.set_child(None::<&gtk::Widget>);
        }
    }
}

/// The answers to "Is this `person`?" for `group`, in a menu over its
/// `card`.
fn show_answers(context: &Rc<PeopleContext>, card: &gtk::Button, group: GroupId, person: PersonId) {
    let name = context.name_of(person);
    let actions = gio::SimpleActionGroup::new();
    for (action, yes) in [("yes", true), ("no", false)] {
        let action = gio::SimpleAction::new(action, None);
        let weak = Rc::downgrade(context);
        action.connect_activate(move |_, _| {
            if let Some(context) = weak.upgrade() {
                context.answer_group(group, person, yes);
            }
        });
        actions.add_action(&action);
    }
    card.insert_action_group("answer", Some(&actions));
    let menu = gio::Menu::new();
    menu.append(Some(&format!("Yes, it is {name}")), Some("answer.yes"));
    menu.append(Some(&format!("No, not {name}")), Some("answer.no"));
    let popover = gtk::PopoverMenu::from_model(Some(&menu));
    popover.set_has_arrow(false);
    popover.set_parent(card);
    popover.connect_closed(|popover| {
        let popover = popover.clone();
        glib::idle_add_local_once(move || popover.unparent());
    });
    popover.popup();
}

/// Everyone, then the unnamed groups, then the hidden people.
pub struct OverviewPage {
    pub widget: gtk::ScrolledWindow,
    empty: gtk::Label,
    people_heading: gtk::Label,
    people: gtk::FlowBox,
    groups_heading: gtk::Label,
    groups: gtk::FlowBox,
    hidden: gtk::Expander,
    hidden_people: gtk::FlowBox,
    /// Cards kept across reads, so a face shown stays shown.
    cards: RefCell<HashMap<CardKey, Card>>,
}

impl OverviewPage {
    fn new(top_inset: i32) -> Self {
        let empty = gtk::Label::new(None);
        empty.add_css_class("people-empty");
        empty.set_wrap(true);
        let people_heading = heading("People");
        let people = flow_box();
        let groups_heading = heading("Who is this?");
        let groups = flow_box();
        let hidden_people = flow_box();
        for (flow, heading) in [(&people, &people_heading), (&groups, &groups_heading)] {
            flow.update_relation(&[gtk::accessible::Relation::LabelledBy(&[
                heading.upcast_ref()
            ])]);
        }
        let hidden = gtk::Expander::new(None);
        hidden.add_css_class("people-hidden");
        hidden.set_child(Some(&hidden_people));

        let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
        content.add_css_class("people-page");
        content.set_margin_top(top_inset);
        for widget in [
            empty.upcast_ref::<gtk::Widget>(),
            people_heading.upcast_ref(),
            people.upcast_ref(),
            groups_heading.upcast_ref(),
            groups.upcast_ref(),
            hidden.upcast_ref(),
        ] {
            content.append(widget);
        }
        let widget = gtk::ScrolledWindow::new();
        widget.set_hscrollbar_policy(gtk::PolicyType::Never);
        widget.set_child(Some(&content));
        widget.add_css_class("people-view");
        Self {
            widget,
            empty,
            people_heading,
            people,
            groups_heading,
            groups,
            hidden,
            hidden_people,
            cards: RefCell::default(),
        }
    }

    fn show(&self, context: &Rc<PeopleContext>, overview: &PeopleOverview, status: &ScanStatus) {
        let started = Instant::now();
        let mut old = self.cards.take();
        for card in old.values() {
            card.detach();
        }
        for flow in [&self.people, &self.groups, &self.hidden_people] {
            flow.remove_all();
        }
        // Shown before they are filled: GTK forgets a box's size when its
        // children change only while it shows, and one that was laid out
        // empty, then filled hidden, would keep no height for its cards.
        let hidden = overview
            .people
            .iter()
            .filter(|person| person.hidden)
            .count();
        let shown = overview.people.len() - hidden;
        self.people_heading.set_visible(shown > 0);
        self.people.set_visible(shown > 0);
        self.groups_heading.set_visible(!overview.groups.is_empty());
        self.groups.set_visible(!overview.groups.is_empty());
        self.hidden.set_visible(hidden > 0);
        let mut cards = HashMap::with_capacity(overview.people.len() + overview.groups.len());
        let mut place = |key: CardKey,
                         flow: &gtk::FlowBox,
                         title: String,
                         subtitle: String,
                         cover: Option<FaceRef>| {
            let card = old.remove(&key).unwrap_or_else(|| Card::new(context, key));
            card.title.set_label(&title);
            card.subtitle.set_label(&subtitle);
            card.avatar.show(&context.source, cover);
            flow.append(&card.button);
            cards.insert(key, card);
        };
        for person in &overview.people {
            let flow = if person.hidden {
                &self.hidden_people
            } else {
                &self.people
            };
            place(
                CardKey::Person(person.id),
                flow,
                person.name.clone(),
                count(person.photos, "photo", "photos"),
                person.cover,
            );
        }
        // Those with a name to confirm first, to answer quickly; each
        // part keeps the largest first.
        let suggested = |group: &&Group| {
            group
                .suggestion
                .and_then(|person| overview.person(person))
                .map(|person| person.name.clone())
        };
        let (asked, unnamed): (Vec<&Group>, Vec<&Group>) = overview
            .groups
            .iter()
            .partition(|group| suggested(group).is_some());
        for group in asked.into_iter().chain(unnamed) {
            let title =
                suggested(&group).map_or_else(|| "Unnamed".to_owned(), |name| format!("{name}?"));
            place(
                CardKey::Group(group.id),
                &self.groups,
                title,
                count(group.faces, "face", "faces"),
                Some(group.cover),
            );
        }
        self.hidden.set_label(Some(&count(
            hidden as u64,
            "hidden person",
            "hidden people",
        )));
        let nothing = overview.people.is_empty() && overview.groups.is_empty();
        self.empty.set_visible(nothing);
        self.empty
            .set_label(if matches!(status, ScanStatus::Scanning { .. }) {
                "Faces show here as Glister finds them."
            } else {
                "No faces found yet."
            });
        self.cards.replace(cards);
        glister_profiler::profile!(
            "people: overview of {} people and {} groups shown in {:.1}ms",
            overview.people.len(),
            overview.groups.len(),
            started.elapsed().as_secs_f64() * 1000.0
        );
    }
}

/// A grid of faces to select and correct. Only the faces in view have
/// widgets and crops. The selection count and the actions on the
/// selection go in the header ([`FaceGrid::header_items`]).
///
/// It fills its page, under the frosted header too, as the timeline does:
/// the grid's top padding (style.css) is the header's inset, inside the
/// scrolled content, so the faces start below the header and scroll under
/// it.
pub struct FaceGrid {
    pub widget: gtk::ScrolledWindow,
    view: gtk::GridView,
    /// The faces' size, which the thumbnail slider sets ([`grid_face`]).
    face_size: Rc<Cell<i32>>,
    /// "3 selected", while faces are.
    selected: gtk::Label,
    /// The actions on the selection, shown while faces are.
    actions: Rc<RefCell<Vec<FaceAction>>>,
    /// Whether the grid is shown, and with it its count and actions.
    active: Rc<Cell<bool>>,
    store: gio::ListStore,
    selection: gtk::MultiSelection,
}

impl FaceGrid {
    /// `automatic` marks the faces the machine assigned. The faces scroll
    /// under the header, `top_inset` tall; the scrollbar starts below it.
    fn new(context: &Rc<PeopleContext>, automatic: bool, top_inset: f32) -> Self {
        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let selection = gtk::MultiSelection::new(Some(store.clone()));
        let factory = gtk::SignalListItemFactory::new();
        let face_size = Rc::new(Cell::new(GRID_FACE));
        let size = Rc::clone(&face_size);
        factory.connect_setup(move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let content = gtk::Box::new(gtk::Orientation::Vertical, 4);
            content.add_css_class("face-cell");
            content.append(&FaceAvatar::new(size.get()));
            let caption = gtk::Label::new(None);
            caption.add_css_class("card-subtitle");
            content.append(&caption);
            item.set_child(Some(&content));
        });
        let source = Rc::clone(&context.source);
        factory.connect_bind(move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let (Some(content), Some(face)) = (
                item.child(),
                item.item().and_downcast::<glib::BoxedAnyObject>(),
            ) else {
                return;
            };
            let face = *face.borrow::<FaceInfo>();
            if let Some(avatar) = content.first_child().and_downcast::<FaceAvatar>() {
                avatar.show(&source, Some(face.face));
            }
            if let Some(caption) = content.last_child().and_downcast::<gtk::Label>() {
                let text = match face.person {
                    Some((_, false)) if automatic => "Automatic",
                    _ => "",
                };
                caption.set_label(text);
                caption.set_visible(!text.is_empty());
            }
        });
        let source = Rc::clone(&context.source);
        factory.connect_unbind(move |_, item| {
            // Scrolled away: drop the crop and its request.
            if let Some(avatar) = item
                .downcast_ref::<gtk::ListItem>()
                .and_then(gtk::ListItem::child)
                .and_then(|content| content.first_child())
                .and_downcast::<FaceAvatar>()
            {
                avatar.show(&source, None);
            }
        });
        let view = gtk::GridView::new(Some(selection.clone()), Some(factory));
        view.set_max_columns(30);
        view.set_enable_rubberband(true);
        view.add_controller(deselect_gesture(&view));
        view.add_css_class("face-grid");
        view.update_property(&[gtk::accessible::Property::Label("Faces")]);
        let weak_context = Rc::downgrade(context);
        let weak_store = store.downgrade();
        view.connect_activate(move |_, position| {
            let (Some(context), Some(store)) = (weak_context.upgrade(), weak_store.upgrade())
            else {
                return;
            };
            let Some(face) = store.item(position).and_downcast::<glib::BoxedAnyObject>() else {
                return;
            };
            let item = face.borrow::<FaceInfo>().face.item;
            // The photos of the faces shown, in order, each once.
            let mut seen = HashSet::new();
            let photos = (0..store.n_items())
                .filter_map(|position| store.item(position).and_downcast::<glib::BoxedAnyObject>())
                .map(|face| face.borrow::<FaceInfo>().face.item)
                .filter(|photo| seen.insert(*photo))
                .collect();
            context.open_photo(photos, item);
        });
        let widget = gtk::ScrolledWindow::new();
        widget.set_hscrollbar_policy(gtk::PolicyType::Never);
        widget.vscrollbar().set_margin_top(top_inset as i32);
        widget.set_vexpand(true);
        widget.set_child(Some(&view));

        let selected = gtk::Label::new(None);
        selected.add_css_class("selection-count");
        selected.set_visible(false);
        let grid = Self {
            widget,
            view,
            face_size,
            selected,
            actions: Rc::default(),
            active: Rc::default(),
            store,
            selection,
        };
        // Faces selected or gone, as after a correction, change what
        // applies.
        let (selected, actions, active) = (
            grid.selected.clone(),
            Rc::clone(&grid.actions),
            Rc::clone(&grid.active),
        );
        let update = move |selection: &gtk::MultiSelection| {
            show_selection(
                &selected,
                &actions.borrow(),
                active.get(),
                selection.selection().size(),
            );
        };
        let on_items = update.clone();
        grid.selection
            .connect_selection_changed(move |selection, _, _| update(selection));
        grid.selection
            .connect_items_changed(move |selection, _, _, _| on_items(selection));
        grid
    }

    /// Adds an action on the selected faces: a button or a linked group.
    fn action(&self, item: HeaderItem) {
        self.add_action(FaceAction {
            widget: item.widget().clone(),
            item: Some(item),
            one_face: false,
        });
    }

    /// Shows `button`, in a group added already, only while exactly one
    /// face is selected.
    fn one_face_button(&self, button: &gtk::Button) {
        self.add_action(FaceAction {
            item: None,
            widget: button.clone().upcast(),
            one_face: true,
        });
    }

    fn add_action(&self, action: FaceAction) {
        self.actions.borrow_mut().push(action);
        self.set_active(self.active.get());
    }

    /// The count and the actions, for the header.
    fn header_items(&self) -> Vec<HeaderItem> {
        std::iter::once(HeaderItem::Pinned(self.selected.clone().upcast()))
            .chain(
                self.actions
                    .borrow()
                    .iter()
                    .filter_map(|action| action.item.clone()),
            )
            .collect()
    }

    /// Shows or hides the count and the actions with the grid.
    fn set_active(&self, active: bool) {
        self.active.set(active);
        show_selection(
            &self.selected,
            &self.actions.borrow(),
            active,
            self.selection.selection().size(),
        );
    }

    /// Shows `faces`, keeping those selected that still are there. When
    /// the same faces come back in the same order, as after a correction,
    /// only those that changed are replaced: the rest of the grid, its
    /// widgets and the selection stay as they are while the user goes on.
    fn set_faces(&self, faces: Vec<FaceInfo>) {
        let started = Instant::now();
        let shown = self.all();
        let same_faces = shown.len() == faces.len()
            && shown
                .iter()
                .zip(&faces)
                .all(|(old, new)| old.face.id == new.face.id);
        if same_faces {
            for (index, (old, new)) in shown.iter().zip(&faces).enumerate() {
                if old != new {
                    let position = index as u32;
                    let selected = self.selection.is_selected(position);
                    self.store
                        .splice(position, 1, &[glib::BoxedAnyObject::new(*new)]);
                    if selected {
                        self.selection.select_item(position, false);
                    }
                }
            }
        } else {
            let selected: HashSet<_> = self.selected().iter().map(|face| face.face.id).collect();
            let objects: Vec<glib::BoxedAnyObject> = faces
                .iter()
                .copied()
                .map(glib::BoxedAnyObject::new)
                .collect();
            self.store.splice(0, self.store.n_items(), &objects);
            for (index, face) in faces.iter().enumerate() {
                if selected.contains(&face.face.id) {
                    self.selection.select_item(index as u32, false);
                }
            }
        }
        glister_profiler::profile!(
            "people: {} faces shown in {:.1}ms",
            faces.len(),
            started.elapsed().as_secs_f64() * 1000.0
        );
    }

    fn faces(&self, only_selected: bool) -> Vec<FaceInfo> {
        (0..self.store.n_items())
            .filter(|&index| !only_selected || self.selection.is_selected(index))
            .filter_map(|index| {
                self.store
                    .item(index)
                    .and_downcast::<glib::BoxedAnyObject>()
            })
            .map(|face| *face.borrow::<FaceInfo>())
            .collect()
    }

    pub fn selected(&self) -> Vec<FaceInfo> {
        self.faces(true)
    }

    pub fn all(&self) -> Vec<FaceInfo> {
        self.faces(false)
    }

    /// Selects every face.
    pub fn select_all(&self) {
        self.selection.select_all();
    }

    /// Clears the selection. Whether it had one.
    pub fn clear_selection(&self) -> bool {
        let had = !self.selection.selection().is_empty();
        self.selection.unselect_all();
        had
    }

    fn clear(&self) {
        self.selection.unselect_all();
        self.store.remove_all();
    }

    /// Shows the faces `size` pixels wide: those made so far, each in its
    /// cell, and those to come.
    fn set_face_size(&self, size: i32) {
        if self.face_size.replace(size) == size {
            return;
        }
        let mut cell = self.view.first_child();
        while let Some(current) = cell {
            cell = current.next_sibling();
            if let Some(avatar) = current
                .first_child()
                .and_then(|content| content.first_child())
                .and_downcast::<FaceAvatar>()
            {
                avatar.set_size_request(size, size);
            }
        }
    }
}

/// "3 selected" while the grid is `active` and faces are selected.
fn show_count(label: &gtk::Label, active: bool, count: u64) {
    label.set_label(&format!("{count} selected"));
    label.set_visible(active && count > 0);
}

/// What a plain click pressed on in a grid of faces.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pressed {
    /// Empty space.
    Nothing,
    /// The only face selected.
    SoleSelected,
    /// Another face.
    Face,
}

/// What is under `x`, `y` in `view`.
pub(crate) fn pressed_on(view: &gtk::GridView, x: f64, y: f64) -> Pressed {
    let mut picked = view.pick(x, y, gtk::PickFlags::DEFAULT);
    while let Some(widget) = picked {
        if widget.parent().as_ref() == Some(view.upcast_ref()) {
            let sole = view
                .model()
                .is_some_and(|selection| selection.selection().size() == 1)
                && widget.state_flags().contains(gtk::StateFlags::SELECTED);
            return if sole {
                Pressed::SoleSelected
            } else {
                Pressed::Face
            };
        }
        picked = widget.parent();
    }
    Pressed::Nothing
}

/// A plain click's release, after GTK's own, which selects the face
/// clicked: as in the timeline, a click on empty space clears the
/// selection, and one on the only face selected deselects it.
pub(crate) fn released_on(view: &gtk::GridView, pressed: Pressed) {
    if pressed != Pressed::Face
        && let Some(selection) = view.model()
    {
        selection.unselect_all();
    }
}

/// The gesture behind [`pressed_on`] and [`released_on`]. Ctrl and Shift
/// clicks, double clicks and drags are left to GTK.
fn deselect_gesture(view: &gtk::GridView) -> gtk::GestureClick {
    let click = gtk::GestureClick::new();
    click.set_button(gdk::BUTTON_PRIMARY);
    let pressed = Rc::new(Cell::new(None));
    let (weak, on_press) = (view.downgrade(), Rc::clone(&pressed));
    click.connect_pressed(move |gesture, presses, x, y| {
        let plain = !gesture
            .current_event_state()
            .intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::SHIFT_MASK);
        let under = weak
            .upgrade()
            .filter(|_| presses == 1 && plain)
            .map(|view| (pressed_on(&view, x, y), x, y));
        on_press.set(under);
    });
    let weak = view.downgrade();
    click.connect_released(move |_, presses, x, y| {
        let (Some(view), Some((under, start_x, start_y))) = (weak.upgrade(), pressed.take()) else {
            return;
        };
        if presses == 1
            && !view.drag_check_threshold(start_x as i32, start_y as i32, x as i32, y as i32)
        {
            released_on(&view, under);
        }
    });
    click
}

/// An action on the selected faces, and whether it takes exactly one:
/// an item of the header, or a button within one.
struct FaceAction {
    item: Option<HeaderItem>,
    widget: gtk::Widget,
    one_face: bool,
}

/// The count and the actions that apply to `count` selected faces, while
/// the grid is shown.
fn show_selection(label: &gtk::Label, actions: &[FaceAction], active: bool, count: u64) {
    show_count(label, active, count);
    for action in actions {
        let applies = if action.one_face {
            count == 1
        } else {
            count > 0
        };
        action.widget.set_visible(active && applies);
    }
}

/// Runs `act` on the grid's selection, or tells the user to select.
fn on_selection(
    context: &Rc<PeopleContext>,
    grid: &Rc<FaceGrid>,
    act: impl Fn(&Rc<PeopleContext>, Vec<FaceInfo>) + 'static,
) -> impl Fn(&gtk::Button) + 'static {
    let context = Rc::downgrade(context);
    let grid = Rc::downgrade(grid);
    move |_| {
        let (Some(context), Some(grid)) = (context.upgrade(), grid.upgrade()) else {
            return;
        };
        let faces = grid.selected();
        if faces.is_empty() {
            context.notifications.show("Select the faces first.");
        } else {
            act(&context, faces);
        }
    }
}

fn ids(faces: &[FaceInfo]) -> Vec<crate::people_source::FaceId> {
    faces.iter().map(|face| face.face.id).collect()
}

/// "Not a face" and "Ignore", on the grid's selection, for the page to
/// place.
fn common_actions(context: &Rc<PeopleContext>, grid: &Rc<FaceGrid>) -> [gtk::Button; 2] {
    let not_face = action_button("Not a face");
    not_face.connect_clicked(on_selection(context, grid, |context, faces| {
        let done = format!(
            "{} marked as not faces.",
            count(faces.len() as u64, "face", "faces")
        );
        context.change(PeopleChange::NotAFace(ids(&faces)), done, |_| {});
    }));
    let ignore = action_button("Ignore");
    ignore.set_tooltip_text(Some("A stranger: leave unnamed and out of the groups"));
    ignore.connect_clicked(on_selection(context, grid, |context, faces| {
        let done = format!(
            "{} ignored. A photo's faces can bring them back.",
            count(faces.len() as u64, "face", "faces")
        );
        context.change(PeopleChange::Ignore(ids(&faces)), done, |_| {});
    }));
    [not_face, ignore]
}

/// A person: their photos in the timeline layout, or their faces to
/// correct.
pub struct PersonPage {
    pub widget: gtk::Stack,
    pub timeline: TimelineView,
    grid: Rc<FaceGrid>,
    /// Photos or faces.
    switch: gtk::Box,
    photos_toggle: gtk::ToggleButton,
    faces_toggle: gtk::ToggleButton,
    /// Whether the page opens on the faces, as last chosen and stored.
    faces_last: Cell<bool>,
    library: Rc<dyn LibrarySource>,
    rename: gtk::Button,
    merge: gtk::Button,
    hide: gtk::Button,
    /// Rename, Merge and Hide, linked.
    person_actions: header_actions::LinkedGroup,
    /// "Use automatic main face", shown with the faces while the user's
    /// choice stands.
    automatic: gtk::Button,
    cover_chosen: Cell<bool>,
    /// The header's thumbnail style switch, shown with the photos.
    style_switch: gtk::Widget,
    person: Cell<Option<PersonId>>,
}

impl PersonPage {
    fn new(
        context: &Rc<PeopleContext>,
        library: Rc<dyn LibrarySource>,
        top_inset: f32,
        style_switch: gtk::Widget,
    ) -> Rc<Self> {
        let timeline = TimelineView::new(Rc::clone(&library), top_inset, None);
        let scroller = gtk::ScrolledWindow::new();
        scroller.set_hscrollbar_policy(gtk::PolicyType::Never);
        scroller.set_child(Some(&timeline));
        let grid = Rc::new(FaceGrid::new(context, true, top_inset));
        let widget = gtk::Stack::new();
        widget.add_named(&scroller, Some("photos"));
        widget.add_named(&grid.widget, Some("faces"));

        let photos_toggle = gtk::ToggleButton::with_label("Photos");
        let faces_toggle = gtk::ToggleButton::with_label("Faces");
        faces_toggle.set_group(Some(&photos_toggle));
        photos_toggle.set_active(true);
        let switch = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        switch.add_css_class("linked");
        switch.add_css_class("style-switch");
        switch.set_valign(gtk::Align::Center);
        switch.append(&photos_toggle);
        switch.append(&faces_toggle);
        let rename = action_button("Rename…");
        let merge = action_button("Merge…");
        merge.set_tooltip_text(Some("Merge into someone else"));
        let hide = action_button("Hide");
        let person_actions = linked(&[&rename, &merge, &hide]);
        let automatic = action_button("Use automatic main face");
        automatic.set_visible(false);

        let page = Rc::new(Self {
            widget,
            timeline,
            grid,
            switch,
            photos_toggle,
            faces_toggle,
            faces_last: Cell::new(false),
            library,
            rename,
            merge,
            hide,
            person_actions,
            automatic,
            cover_chosen: Cell::new(false),
            style_switch,
            person: Cell::new(None),
        });

        let read = page.library.person_page_faces();
        let weak = Rc::downgrade(&page);
        let weak_context = Rc::downgrade(context);
        glib::spawn_future_local(async move {
            let faces = read.await;
            let (Some(page), Some(context)) = (weak.upgrade(), weak_context.upgrade()) else {
                return;
            };
            match faces {
                Ok(faces) => page.faces_last.set(faces),
                Err(error) => context.notifications.show(&error),
            }
        });
        let weak = Rc::downgrade(&page);
        let weak_context = Rc::downgrade(context);
        page.faces_toggle.connect_toggled(move |toggle| {
            let Some(page) = weak.upgrade() else {
                return;
            };
            let faces = toggle.is_active();
            page.show_faces(faces);
            // The next page opens on the view chosen.
            if page.faces_last.replace(faces) != faces {
                let stored = page.library.set_person_page_faces(faces);
                let context = weak_context.clone();
                glib::spawn_future_local(async move {
                    if let (Err(error), Some(context)) = (stored.await, context.upgrade()) {
                        context.notifications.show(&error);
                    }
                });
            }
        });
        let weak = Rc::downgrade(&page);
        let weak_context = Rc::downgrade(context);
        page.rename.connect_clicked(move |button| {
            if let (Some(page), Some(context)) = (weak.upgrade(), weak_context.upgrade())
                && let Some(person) = page.person.get()
            {
                rename_person(&context, &header_actions::anchor(button), person);
            }
        });
        let weak = Rc::downgrade(&page);
        let weak_context = Rc::downgrade(context);
        page.merge.connect_clicked(move |button| {
            if let (Some(page), Some(context)) = (weak.upgrade(), weak_context.upgrade())
                && let Some(person) = page.person.get()
            {
                merge_person(&context, &header_actions::anchor(button), person);
            }
        });
        let weak = Rc::downgrade(&page);
        let weak_context = Rc::downgrade(context);
        page.hide.connect_clicked(move |_| {
            let (Some(page), Some(context)) = (weak.upgrade(), weak_context.upgrade()) else {
                return;
            };
            let Some(person) = page.person.get() else {
                return;
            };
            let hidden = context
                .overview
                .borrow()
                .person(person)
                .is_some_and(|person| person.hidden);
            let name = context.name_of(person);
            let done = if hidden {
                format!("{name} is shown in People again.")
            } else {
                format!("{name} is hidden from People.")
            };
            context.change(
                PeopleChange::Hide {
                    person,
                    hidden: !hidden,
                },
                done,
                |_| {},
            );
        });
        page.add_face_actions(context);
        page
    }

    fn add_face_actions(self: &Rc<Self>, context: &Rc<PeopleContext>) {
        let grid = &self.grid;
        let confirm = action_button("Confirm");
        confirm.add_css_class("suggested-action");
        confirm.set_tooltip_text(Some("Yes, these faces are this person"));
        let not_them = action_button("Not them");
        not_them.set_tooltip_text(Some("These faces are someone else, or a stranger"));
        let move_to = action_button("Move to…");
        move_to.set_tooltip_text(Some("These faces are someone else: name them"));
        let page = Rc::downgrade(self);
        confirm.connect_clicked(on_selection(context, grid, move |context, faces| {
            if let Some(person) = page.upgrade().and_then(|page| page.person.get()) {
                context.assign(faces, Choice::Existing(person));
            }
        }));
        let page = Rc::downgrade(self);
        not_them.connect_clicked(on_selection(context, grid, move |context, faces| {
            if let Some(person) = page.upgrade().and_then(|page| page.person.get()) {
                let done = format!(
                    "{} not {}.",
                    faces_text(faces.len()),
                    context.name_of(person)
                );
                context.change(
                    PeopleChange::Reject {
                        faces: ids(&faces),
                        person,
                    },
                    done,
                    |_| {},
                );
            }
        }));
        let page = Rc::downgrade(self);
        let anchor = move_to.clone();
        move_to.connect_clicked(on_selection(context, grid, move |context, faces| {
            let except = page.upgrade().and_then(|page| page.person.get());
            let assign = Rc::downgrade(context);
            let anchor = header_actions::anchor(&anchor);
            name_chooser::choose_person(&anchor, context.people_but(except), true, move |choice| {
                if let Some(context) = assign.upgrade() {
                    context.assign(faces.clone(), choice);
                }
            });
        }));
        let [not_face, ignore] = common_actions(context, grid);
        let choose = self.main_face_actions(context);
        // Every action on the selection, one group.
        grid.action(HeaderItem::Group(linked(&[
            &confirm, &not_them, &not_face, &ignore, &move_to, &choose,
        ])));
        grid.one_face_button(&choose);
    }

    /// "Use as main face" on one selected face, returned, and back to
    /// automatic.
    fn main_face_actions(self: &Rc<Self>, context: &Rc<PeopleContext>) -> gtk::Button {
        let choose = action_button("Use as main face");
        choose.set_tooltip_text(Some("Show this face for them in People"));
        let page = Rc::downgrade(self);
        let weak_context = Rc::downgrade(context);
        choose.connect_clicked(move |_| {
            let (Some(page), Some(context)) = (page.upgrade(), weak_context.upgrade()) else {
                return;
            };
            let Some(person) = page.person.get() else {
                return;
            };
            let &[face] = page.grid.selected().as_slice() else {
                context.notifications.show("Select one face first.");
                return;
            };
            let done = format!("This face now stands for {}.", context.name_of(person));
            let face = Some(face.face.id);
            context.change(PeopleChange::MainFace { person, face }, done, |_| {});
        });
        let page = Rc::downgrade(self);
        let weak_context = Rc::downgrade(context);
        self.automatic.connect_clicked(move |_| {
            let (Some(page), Some(context)) = (page.upgrade(), weak_context.upgrade()) else {
                return;
            };
            if let Some(person) = page.person.get() {
                let done = format!(
                    "{}'s main face is chosen automatically again.",
                    context.name_of(person)
                );
                let change = PeopleChange::MainFace { person, face: None };
                context.change(change, done, |_| {});
            }
        });
        choose
    }

    /// The page's actions, for the header: those on the selected photos or
    /// faces, whichever are shown, then, set apart, those on the person.
    /// `photos` are the photos' selection items, which show while photos
    /// are selected.
    pub fn header_items(&self, photos: Vec<HeaderItem>) -> Vec<HeaderItem> {
        let mut items = photos;
        items.extend(self.grid.header_items());
        items.extend([
            HeaderItem::separator(),
            HeaderItem::Menu(self.automatic.clone()),
            HeaderItem::Group(self.person_actions.clone()),
        ]);
        items
    }

    /// Photos or faces: a control for the header's right side.
    pub fn view_switch(&self) -> gtk::Widget {
        self.switch.clone().upcast()
    }

    fn show_faces(&self, faces: bool) {
        self.widget
            .set_visible_child_name(if faces { "faces" } else { "photos" });
        self.style_switch.set_visible(!faces);
        self.grid.set_active(faces);
        self.automatic.set_visible(faces && self.cover_chosen.get());
    }

    /// Opens on `person`, showing their photos or their faces, as last
    /// chosen. `summary` is what the overview read of them.
    fn open(&self, person: PersonId, summary: Option<&Person>) {
        if self.person.replace(Some(person)) != Some(person) {
            self.timeline.set_items(Vec::new());
            self.grid.clear();
        }
        let faces = self.faces_last.get();
        // Activating one toggle of the switch deactivates the other.
        if faces {
            self.faces_toggle.set_active(true);
        } else {
            self.photos_toggle.set_active(true);
        }
        self.show_faces(faces);
        self.show_state(summary);
    }

    /// Shows whether they are hidden and whether the user chose their main
    /// face.
    fn show_state(&self, summary: Option<&Person>) {
        let hidden = summary.is_some_and(|person| person.hidden);
        self.cover_chosen
            .set(summary.is_some_and(|person| person.cover_chosen));
        self.automatic
            .set_visible(self.showing_faces() && self.cover_chosen.get());
        self.hide.set_label(if hidden { "Show" } else { "Hide" });
        self.hide.set_tooltip_text(Some(if hidden {
            "Show in People again"
        } else {
            "Leave out of People, keeping their faces"
        }));
    }

    /// Whether the faces, not the photos, are shown.
    pub fn showing_faces(&self) -> bool {
        self.faces_toggle.is_active()
    }
}

fn rename_person(context: &Rc<PeopleContext>, anchor: &gtk::Widget, person: PersonId) {
    let entry = gtk::Entry::new();
    entry.set_text(&context.name_of(person));
    entry.set_activates_default(false);
    let popover = gtk::Popover::new();
    popover.set_child(Some(&entry));
    popover.set_parent(anchor);
    popover.connect_closed(|popover| {
        let popover = popover.clone();
        glib::idle_add_local_once(move || popover.unparent());
    });
    let weak = Rc::downgrade(context);
    let shown = popover.clone();
    entry.connect_activate(move |entry| {
        let name = entry.text().trim().to_owned();
        shown.popdown();
        let Some(context) = weak.upgrade() else {
            return;
        };
        if name.is_empty() || name == context.name_of(person) {
            return;
        }
        let done = format!("Renamed {name}.");
        context.change(PeopleChange::Rename { person, name }, done, |_| {});
    });
    popover.popup();
    entry.grab_focus();
}

fn merge_person(context: &Rc<PeopleContext>, anchor: &gtk::Widget, from: PersonId) {
    let weak = Rc::downgrade(context);
    let parent = anchor.root().and_downcast::<gtk::Window>();
    name_chooser::choose_person(
        anchor,
        context.people_but(Some(from)),
        false,
        move |choice| {
            let (Some(context), Choice::Existing(into)) = (weak.upgrade(), choice) else {
                return;
            };
            let (from_name, into_name) = (context.name_of(from), context.name_of(into));
            let dialog = gtk::AlertDialog::builder()
                .message(format!("Merge {from_name} into {into_name}?"))
                .detail(format!(
                    "{from_name}'s faces become {into_name}'s, and {from_name} is gone. \
                 This cannot be undone."
                ))
                .buttons(["Cancel", "Merge"])
                .cancel_button(0)
                .default_button(0)
                .modal(true)
                .build();
            let parent = parent.clone();
            glib::spawn_future_local(async move {
                if dialog.choose_future(parent.as_ref()).await != Ok(1) {
                    return;
                }
                let done = format!("Merged {from_name} into {into_name}.");
                let go = Rc::downgrade(&context);
                context.change(PeopleChange::Merge { from, into }, done, move |stored| {
                    if stored && let Some(context) = go.upgrade() {
                        context.go(Page::Person(into));
                    }
                });
            });
        },
    );
}

/// An unnamed group: name it, answer "Is this X?", or correct its faces.
pub struct GroupPage {
    pub widget: gtk::ScrolledWindow,
    grid: Rc<FaceGrid>,
    /// "Is this X?", and its answers.
    question: gtk::Label,
    yes: gtk::Button,
    no: gtk::Button,
    name: gtk::Button,
    group: Cell<Option<GroupId>>,
    suggested: Cell<Option<PersonId>>,
}

impl GroupPage {
    fn new(context: &Rc<PeopleContext>, top_inset: f32) -> Rc<Self> {
        let grid = Rc::new(FaceGrid::new(context, false, top_inset));
        let question = gtk::Label::new(None);
        question.add_css_class("suggestion-question");
        // A long name shortens rather than widening the header.
        question.set_ellipsize(gtk::pango::EllipsizeMode::End);
        question.set_max_width_chars(32);
        let yes = action_button("Yes");
        yes.add_css_class("suggested-action");
        let no = action_button("No");
        let widget = grid.widget.clone();

        let name = action_button("Name…");
        name.set_tooltip_text(Some("Name these faces, or those selected"));
        name.add_css_class("suggested-action");

        let page = Rc::new(Self {
            widget,
            grid,
            question,
            yes,
            no,
            name,
            group: Cell::new(None),
            suggested: Cell::new(None),
        });
        page.show_suggestion(None);
        let weak = Rc::downgrade(&page);
        let weak_context = Rc::downgrade(context);
        page.name.connect_clicked(move |button| {
            let (Some(page), Some(context)) = (weak.upgrade(), weak_context.upgrade()) else {
                return;
            };
            // The selection splits it; nothing selected names all.
            let mut faces = page.grid.selected();
            if faces.is_empty() {
                faces = page.grid.all();
            }
            let assign = Rc::downgrade(&context);
            name_chooser::choose_person(button, context.people_but(None), true, move |choice| {
                if let Some(context) = assign.upgrade() {
                    context.assign(faces.clone(), choice);
                }
            });
        });
        for (button, yes) in [(&page.yes, true), (&page.no, false)] {
            let weak = Rc::downgrade(&page);
            let weak_context = Rc::downgrade(context);
            button.connect_clicked(move |_| {
                let (Some(page), Some(context)) = (weak.upgrade(), weak_context.upgrade()) else {
                    return;
                };
                let Some(person) = page.suggested.get() else {
                    return;
                };
                context.answer(page.grid.all(), person, yes);
            });
        }
        let [not_face, ignore] = common_actions(context, &page.grid);
        page.grid
            .action(HeaderItem::Group(linked(&[&not_face, &ignore])));
        page.grid.set_active(true);
        page
    }

    /// The page's actions, for the header: the suggestion's answers,
    /// "Name…", then the actions on the selected faces.
    pub fn header_items(&self) -> Vec<HeaderItem> {
        let mut items: Vec<HeaderItem> = [
            self.question.upcast_ref::<gtk::Widget>(),
            self.yes.upcast_ref(),
            self.no.upcast_ref(),
            self.name.upcast_ref(),
        ]
        .into_iter()
        .map(|widget| HeaderItem::Pinned(widget.clone()))
        .collect();
        items.extend(self.grid.header_items());
        items
    }

    /// "Is this X?" for `person`, or nothing.
    fn show_suggestion(&self, person: Option<String>) {
        for widget in [
            self.question.upcast_ref::<gtk::Widget>(),
            self.yes.upcast_ref(),
            self.no.upcast_ref(),
        ] {
            widget.set_visible(person.is_some());
        }
        if let Some(name) = person {
            self.question.set_label(&format!("Is this {name}?"));
        }
    }

    fn open(&self, group: GroupId) {
        if self.group.replace(Some(group)) != Some(group) {
            self.grid.clear();
            self.show_suggestion(None);
        }
    }

    fn show(&self, context: &PeopleContext, faces: Vec<FaceInfo>) {
        let suggested = self.group.get().and_then(|group| context.suggestion(group));
        self.suggested.set(suggested);
        self.show_suggestion(suggested.map(|person| context.name_of(person)));
        self.grid.set_faces(faces);
    }
}

/// The People pages, and what they read.
pub struct PeoplePages {
    pub context: Rc<PeopleContext>,
    pub overview: OverviewPage,
    pub person: Rc<PersonPage>,
    pub group: Rc<GroupPage>,
    sidebar: Rc<Sidebar>,
    /// The timeline's items, which the person's photos are taken from.
    items: Rc<RefCell<Vec<TimelineItem>>>,
    /// Counts reads, so that only the latest is shown.
    reads: Cell<u64>,
    /// The scan under way, in the notifications of every view.
    scan: RefCell<Option<Job>>,
    /// The scan's status as last shown.
    scan_status: RefCell<ScanStatus>,
}

impl PeoplePages {
    pub fn new(
        context: Rc<PeopleContext>,
        library: Rc<dyn LibrarySource>,
        sidebar: Rc<Sidebar>,
        items: Rc<RefCell<Vec<TimelineItem>>>,
        top_inset: f32,
        style_switch: gtk::Widget,
    ) -> Rc<Self> {
        Rc::new(Self {
            overview: OverviewPage::new(top_inset as i32),
            person: PersonPage::new(&context, library, top_inset, style_switch),
            group: GroupPage::new(&context, top_inset),
            context,
            sidebar,
            items,
            reads: Cell::new(0),
            scan: RefCell::default(),
            scan_status: RefCell::default(),
        })
    }

    /// Prepares `page` to show at once, before its data arrive.
    pub fn open(&self, page: Page) {
        match page {
            Page::Person(person) => {
                let overview = self.context.overview.borrow();
                self.person.open(person, overview.person(person));
            }
            Page::Group(group) => self.group.open(group),
            _ => {}
        }
    }

    /// Shows the scan's status in the notifications: how far it is while
    /// it runs, in every view, and why it stopped, until closed.
    pub fn show_status(&self) {
        let status = self.context.source.scan_status();
        if self.scan_status.replace(status.clone()) == status {
            return;
        }
        let notifications = &self.context.notifications;
        let text = scan_text(&status).unwrap_or_default();
        match status {
            ScanStatus::Scanning { scanned, total, .. } if total > 0 => {
                let mut scan = self.scan.borrow_mut();
                scan.get_or_insert_with(|| notifications.start_job(&text, None))
                    .progress(scanned as f64 / total as f64, &text);
            }
            ScanStatus::Failed(_) => {
                self.scan.replace(None);
                notifications.show_problem(&text);
            }
            _ => {
                self.scan.replace(None);
            }
        }
    }

    /// Reads People again, for the sidebar and the page shown, `page`.
    /// Returns the page to go to instead, when `page` is gone.
    pub fn refresh(self: &Rc<Self>, page: Page) -> LocalFuture<Option<Page>> {
        let pages = Rc::clone(self);
        Box::pin(async move {
            let read = pages.reads.get() + 1;
            pages.reads.set(read);
            let source = Rc::clone(&pages.context.source);
            let overview = match source.overview().await {
                Ok(overview) => overview,
                Err(error) => {
                    pages.context.notifications.show(&error);
                    return None;
                }
            };
            if pages.reads.get() != read {
                return None;
            }
            let shown = overview
                .people
                .iter()
                .filter(|person| !person.hidden)
                .count();
            pages.sidebar.set_people(Some(shown));
            // Rebuilt only when shown: it costs the main loop about 0.1 s
            // per 2,000 groups, after every correction made elsewhere.
            if page == Page::People {
                let status = source.scan_status();
                pages.overview.show(&pages.context, &overview, &status);
            }
            pages.context.overview.replace(overview);
            match page {
                Page::Person(person) => {
                    {
                        let overview = pages.context.overview.borrow();
                        let Some(summary) = overview.person(person) else {
                            return Some(Page::People);
                        };
                        pages.person.show_state(Some(summary));
                    }
                    let (items, faces) = (source.person_items(person), source.person_faces(person));
                    let (items, faces) = (items.await, faces.await);
                    if pages.reads.get() != read || pages.person.person.get() != Some(person) {
                        return None;
                    }
                    match (items, faces) {
                        (Ok(items), Ok(faces)) => {
                            let theirs: HashSet<ItemId> = items.into_iter().collect();
                            // Hidden ones stay out, as on the timeline.
                            let items = pages
                                .items
                                .borrow()
                                .iter()
                                .filter(|item| !item.hidden && theirs.contains(&item.id))
                                .cloned()
                                .collect();
                            pages.person.timeline.set_items(items);
                            pages.person.grid.set_faces(faces);
                        }
                        (Err(error), _) | (_, Err(error)) => {
                            pages.context.notifications.show(&error)
                        }
                    }
                }
                Page::Group(group) => {
                    if !pages
                        .context
                        .overview
                        .borrow()
                        .groups
                        .iter()
                        .any(|candidate| candidate.id == group)
                    {
                        return Some(Page::People);
                    }
                    let faces = source.group_faces(group).await;
                    if pages.reads.get() != read || pages.group.group.get() != Some(group) {
                        return None;
                    }
                    match faces {
                        Ok(faces) => pages.group.show(&pages.context, faces),
                        Err(error) => pages.context.notifications.show(&error),
                    }
                }
                _ => {}
            }
            None
        })
    }

    /// The grid of faces shown, if any: a person's faces, or a group's.
    pub fn shown_grid(&self) -> Option<&FaceGrid> {
        [&self.person.grid, &self.group.grid]
            .into_iter()
            .map(|grid| &**grid)
            .find(|grid| grid.widget.is_mapped())
    }

    /// Sizes the faces of the grids for the thumbnail slider at
    /// `tile_size`.
    pub fn set_tile_size(&self, tile_size: f64) {
        let size = grid_face(tile_size);
        self.person.grid.set_face_size(size);
        self.group.grid.set_face_size(size);
    }

    /// The page's title in the header.
    pub fn title(&self, page: Page) -> String {
        match page {
            Page::Person(person) => self.context.name_of(person),
            Page::Group(_) => "Who is this?".to_owned(),
            _ => "People".to_owned(),
        }
    }

    /// Forgets every person and group: People was turned off or deleted.
    pub fn clear(&self) {
        // A read in flight is of what was there before.
        self.reads.set(self.reads.get() + 1);
        self.context.overview.replace(PeopleOverview::default());
        self.overview
            .show(&self.context, &PeopleOverview::default(), &ScanStatus::Off);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scan_reads_as_a_sentence() {
        assert_eq!(scan_text(&ScanStatus::Done), None);
        assert_eq!(
            scan_text(&ScanStatus::Scanning {
                scanned: 3,
                total: 10,
                paused: true
            })
            .as_deref(),
            Some("Paused on battery: 3 of 10 photos done locally.")
        );
        assert_eq!(count(1, "photo", "photos"), "1 photo");
        assert_eq!(count(2, "photo", "photos"), "2 photos");
    }
}
