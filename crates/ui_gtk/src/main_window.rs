// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The main window: the sidebar and the page shown, with the frosted
//! header and notes floating over their top and bottom. The pages are the
//! timeline, People and its people and groups, and the settings. The
//! viewer opens over them, from a timeline or a face.
//!
//! Going back is one path, for Esc and the back buttons alike: out of the
//! viewer's faces mode, out of the viewer, then to the previous page. On a
//! page reached from the sidebar, there is nowhere to go back to. Popovers
//! and dialogs take Esc first, to close themselves.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::{Rc, Weak},
    time::{Duration, Instant},
};

use gtk::{gio, glib, prelude::*};

use crate::{
    frame_profile,
    glass::{GlassFrame, Pane},
    header::{DEFAULT_STYLE, HEADER_HEIGHT, Header},
    header_actions::{HeaderActions, HeaderItem},
    notifications::{NOTE_RADIUS, Notifications},
    people_pages::{PeopleContext, PeoplePages},
    people_source::{GroupId, PeopleSource, PersonId},
    scrubber::YearScrubber,
    settings_page::SettingsPage,
    sidebar::{Destination, Sidebar},
    source::{ItemId, LibrarySource, MediaKind, TimelineItem},
    timeline_view::TimelineView,
    viewer::Viewer,
};

/// Space between the header and the first row beneath it.
const HEADER_CLEARANCE: f32 = 8.0;

/// The date bubble's corner radius, as its CSS draws it.
const BUBBLE_RADIUS: f32 = 8.0;

const DEFAULT_WIDTH: i32 = 1400;
const DEFAULT_HEIGHT: i32 = 900;

/// After People changed, how long before it is read again: a scan's
/// batches then cost one read each.
const PEOPLE_READ_PAUSE: Duration = Duration::from_millis(500);

/// What the window shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Photos,
    People,
    Person(PersonId),
    Group(GroupId),
    Settings,
}

impl Page {
    fn name(self) -> &'static str {
        match self {
            Page::Photos => "photos",
            Page::People => "people",
            Page::Person(_) => "person",
            Page::Group(_) => "group",
            Page::Settings => "settings",
        }
    }

    fn is_people(self) -> bool {
        matches!(self, Page::People | Page::Person(_) | Page::Group(_))
    }
}

/// Which page is shown, and the way back.
struct Navigation {
    stack: gtk::Stack,
    back: gtk::Button,
    title: gtk::Label,
    actions: HeaderActions,
    timeline_controls: gtk::Box,
    sidebar: Rc<Sidebar>,
    people: Option<Rc<PeoplePages>>,
    viewer: Rc<Viewer>,
    /// The window's header, which the viewer's replaces while open.
    header: gtk::Widget,
    /// The sidebar and the pages, out of focus's reach while the viewer
    /// is open.
    content: gtk::Widget,
    /// What had the focus when the viewer opened: it gets it back.
    return_focus: RefCell<Option<glib::WeakRef<gtk::Widget>>>,
    current: Cell<Page>,
    history: RefCell<Vec<Page>>,
    /// Whether People is on.
    enabled: Cell<bool>,
}

impl Navigation {
    /// Goes to `page`; back returns here.
    fn go(self: &Rc<Self>, page: Page) {
        let current = self.current.get();
        if page == current {
            return;
        }
        self.history.borrow_mut().push(current);
        self.show(page);
    }

    /// Goes to `page` from the sidebar: back has nowhere to go.
    fn go_top(self: &Rc<Self>, page: Page) {
        self.history.borrow_mut().clear();
        self.show(page);
    }

    /// Goes back one level: Esc and every back button.
    fn back(self: &Rc<Self>) {
        if self.viewer.back() {
            return;
        }
        let previous = self.history.borrow_mut().pop();
        if let Some(page) = previous {
            self.show(page);
        }
    }

    /// Opens the viewer on `items` at `index`, from the timeline `origin`
    /// if any; `faces` opens it in the faces mode.
    fn open(
        self: &Rc<Self>,
        items: Vec<TimelineItem>,
        index: usize,
        origin: Option<&TimelineView>,
        faces: bool,
    ) {
        if !self.viewer.is_open() {
            let focus = self.content.root().and_then(|root| root.focus());
            self.return_focus
                .replace(focus.map(|widget| widget.downgrade()));
        }
        self.content.set_can_focus(false);
        self.header.set_visible(false);
        self.viewer.open(items, index, origin, faces);
    }

    /// The viewer is closing: the window is usable again, and the focus
    /// returns where the viewer was opened from.
    fn viewer_closing(&self) {
        self.header.set_visible(true);
        self.content.set_can_focus(true);
        if let Some(widget) = self
            .return_focus
            .take()
            .and_then(|widget| widget.upgrade())
            .filter(WidgetExt::is_drawable)
        {
            widget.grab_focus();
        }
    }

    fn show(self: &Rc<Self>, page: Page) {
        let started = Instant::now();
        self.current.set(page);
        self.history.borrow_mut().retain(|earlier| *earlier != page);
        self.back.set_visible(!self.history.borrow().is_empty());
        let mut timeline = page == Page::Photos;
        let mut actions = Vec::new();
        let title = match (page, &self.people) {
            (Page::Photos, _) => "Photos".to_owned(),
            (Page::Settings, _) => "Settings".to_owned(),
            (_, Some(people)) => {
                people.open(page);
                match page {
                    Page::Person(_) => {
                        actions = people.person.header_items();
                        timeline = !people.person.showing_faces();
                    }
                    Page::Group(_) => actions = people.group.header_items(),
                    _ => {}
                }
                people.title(page)
            }
            (_, None) => "People".to_owned(),
        };
        if matches!(page, Page::Photos | Page::Person(_)) {
            actions.push(HeaderItem::Pinned(self.timeline_controls.clone().upcast()));
        }
        self.actions.set_items(actions);
        self.title.set_label(&title);
        self.timeline_controls.set_visible(timeline);
        self.stack.set_visible_child_name(page.name());
        self.sidebar.select(match page {
            Page::Photos => Some(Destination::Photos),
            Page::Settings => None,
            _ => Some(Destination::People),
        });
        glister_profiler::profile!(
            "view: {} switched in {:.2}ms",
            page.name(),
            started.elapsed().as_secs_f64() * 1000.0
        );
        frame_profile::next_paint(
            &self.stack,
            started,
            format!("view: {} first painted", page.name()),
        );
        if page.is_people() {
            self.refresh();
        }
    }

    /// Reads People again for the page shown, going elsewhere if that
    /// page's person or group is gone.
    fn refresh(self: &Rc<Self>) {
        let Some(people) = self.people.clone() else {
            return;
        };
        if !self.enabled.get() {
            return;
        }
        let navigation = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let Some(page) = navigation
                .upgrade()
                .map(|navigation| navigation.current.get())
            else {
                return;
            };
            if let Some(instead) = people.refresh(page).await
                && let Some(navigation) = navigation.upgrade()
                && navigation.current.get() == page
            {
                navigation.show(instead);
            } else if let Some(navigation) = navigation.upgrade()
                && navigation.current.get() == page
                && page.is_people()
            {
                // The person's name may have changed.
                navigation.title.set_label(&people.title(page));
            }
        });
    }

    /// People was turned on or off, or deleted.
    fn set_enabled(self: &Rc<Self>, on: bool) {
        self.enabled.set(on);
        self.viewer.set_people_enabled(on);
        let Some(people) = &self.people else {
            return;
        };
        if on {
            self.sidebar.set_people(Some(0));
            self.refresh();
        } else {
            self.sidebar.set_people(None);
            people.clear();
            self.history.borrow_mut().retain(|page| !page.is_people());
            if self.current.get().is_people() {
                self.show(Page::Photos);
            } else if self.current.get() == Page::Settings && self.history.borrow().is_empty() {
                // Back has to lead somewhere: Photos.
                self.history.borrow_mut().push(Page::Photos);
            }
        }
    }
}

/// Opens the viewer on an item of `view` when it is activated.
fn open_on_activation(view: &TimelineView, navigation: Weak<Navigation>) {
    view.connect_item_activated(move |view, index| {
        if let Some(navigation) = navigation.upgrade() {
            navigation.open(view.items(), index as usize, Some(view), false);
        }
    });
}

/// "Faces in this photo…" on a secondary click on a photo of `view`; the
/// menu hangs from `host`, which holds the view.
fn add_photo_menu(view: &TimelineView, host: &gtk::Box, navigation: Weak<Navigation>) {
    let click = gtk::GestureClick::new();
    click.set_button(gtk::gdk::BUTTON_SECONDARY);
    let weak_view = view.downgrade();
    let host = host.downgrade();
    click.connect_pressed(move |gesture, _, x, y| {
        let (Some(view), Some(host), Some(navigation)) =
            (weak_view.upgrade(), host.upgrade(), navigation.upgrade())
        else {
            return;
        };
        if !navigation.enabled.get() {
            return;
        }
        let Some(item) = view.item_at(x as f32, y as f32) else {
            return;
        };
        if item.kind != MediaKind::Photo {
            return;
        }
        gesture.set_state(gtk::EventSequenceState::Claimed);
        let Some(point) = view.compute_point(&host, &gtk::graphene::Point::new(x as f32, y as f32))
        else {
            return;
        };
        let faces = gtk::Button::with_label("Faces in this photo…");
        faces.add_css_class("flat");
        let popover = gtk::Popover::new();
        popover.set_child(Some(&faces));
        popover.set_has_arrow(false);
        popover.set_pointing_to(Some(&gtk::gdk::Rectangle::new(
            point.x() as i32,
            point.y() as i32,
            1,
            1,
        )));
        popover.set_parent(&host);
        popover.connect_closed(|popover| {
            let popover = popover.clone();
            glib::idle_add_local_once(move || popover.unparent());
        });
        let shown = popover.clone();
        let weak_view = view.downgrade();
        let navigation = Rc::downgrade(&navigation);
        faces.connect_clicked(move |_| {
            shown.popdown();
            if let (Some(view), Some(navigation)) = (weak_view.upgrade(), navigation.upgrade()) {
                let items = view.items();
                if let Some(index) = items.iter().position(|shown| shown.id == item.id) {
                    navigation.open(items, index, Some(&view), true);
                }
            }
        });
        popover.popup();
    });
    view.add_controller(click);
}

pub fn build(
    app: &gtk::Application,
    source: Rc<dyn LibrarySource>,
    people: Option<Rc<dyn PeopleSource>>,
    origin: Option<glister_profiler::ProfileScope>,
) -> gtk::ApplicationWindow {
    let window = gtk::ApplicationWindow::new(app);
    window.set_title(Some("Glister"));
    window.set_default_size(DEFAULT_WIDTH, DEFAULT_HEIGHT);
    // The frosted header inside the content is the title bar. An empty,
    // hidden titlebar widget keeps GTK's client-side frame (shadow,
    // rounded corners, resize edges) without a title bar of its own.
    let no_titlebar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    no_titlebar.set_visible(false);
    window.set_titlebar(Some(&no_titlebar));

    let top_inset = HEADER_HEIGHT as f32 + HEADER_CLEARANCE;
    let view = TimelineView::new(source.clone(), top_inset, origin);
    view.set_style(DEFAULT_STYLE);
    let scroller = gtk::ScrolledWindow::new();
    scroller.set_child(Some(&view));
    scroller.set_hscrollbar_policy(gtk::PolicyType::Never);
    // The year scrubber stands in for the scrollbar.
    scroller.set_vscrollbar_policy(gtk::PolicyType::External);
    scroller.set_hexpand(true);

    let bubble = gtk::Label::new(None);
    bubble.add_css_class("date-bubble");
    let scrubber = YearScrubber::new(&view, &scroller.vadjustment(), &bubble, top_inset);
    let sidebar = Rc::new(Sidebar::new(HEADER_HEIGHT + HEADER_CLEARANCE as i32));

    let photos = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    photos.append(&scroller);
    photos.append(&scrubber);
    let stack = gtk::Stack::new();
    stack.add_css_class("pages");
    stack.set_hexpand(true);
    stack.add_named(&photos, Some(Page::Photos.name()));

    let pages_and_sidebar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    pages_and_sidebar.append(&sidebar.widget);
    pages_and_sidebar.append(&stack);

    let header = Header::new("Photos");
    let notifications = Notifications::new();
    let context = people
        .map(|people| PeopleContext::new(people, notifications.clone(), header.pending.clone()));
    let viewer = Viewer::new(source.clone(), context.as_ref(), &notifications);
    let content = gtk::Overlay::new();
    content.set_child(Some(&pages_and_sidebar));
    content.add_overlay(&viewer.widget);
    let frame = GlassFrame::new(&content);
    frame.add_pane(&header.widget, Pane::Frosted { corner_radius: 0.0 });
    frame.add_pane(
        &bubble,
        Pane::Frosted {
            corner_radius: BUBBLE_RADIUS,
        },
    );
    frame.add_pane(
        &notifications.widget,
        Pane::Frosted {
            corner_radius: NOTE_RADIUS,
        },
    );
    window.set_child(Some(&frame));

    // The timeline's items, which a person's photos are taken from.
    let items: Rc<RefCell<Vec<TimelineItem>>> = Rc::default();
    let pages = context.as_ref().map(|context| {
        PeoplePages::new(
            Rc::clone(context),
            source.clone(),
            Rc::clone(&sidebar),
            Rc::clone(&items),
            top_inset,
            header.timeline_controls.clone().upcast(),
        )
    });
    header.menu.set_visible(pages.is_some());
    let navigation = Rc::new(Navigation {
        stack: stack.clone(),
        back: header.back.clone(),
        title: header.title.clone(),
        actions: header.actions.clone(),
        timeline_controls: header.timeline_controls.clone(),
        sidebar: Rc::clone(&sidebar),
        people: pages.clone(),
        viewer: Rc::clone(&viewer),
        header: header.widget.clone().upcast(),
        content: pages_and_sidebar.clone().upcast(),
        return_focus: RefCell::default(),
        current: Cell::new(Page::Photos),
        history: RefCell::default(),
        enabled: Cell::new(false),
    });
    let weak_viewer = Rc::downgrade(&viewer);
    let weak = Rc::downgrade(&navigation);
    let settings = SettingsPage::new(
        source.clone(),
        context.as_ref(),
        &notifications,
        top_inset as i32,
        move |blurred| {
            if let Some(viewer) = weak_viewer.upgrade() {
                viewer.set_blurred(blurred);
            }
        },
        move |on| {
            if let Some(navigation) = weak.upgrade() {
                navigation.set_enabled(on);
            }
        },
    );
    stack.add_named(&settings.widget, Some(Page::Settings.name()));
    let weak = Rc::downgrade(&navigation);
    let open_settings = gio::ActionEntry::builder("settings")
        .activate(move |_: &gtk::ApplicationWindow, _, _| {
            if let Some(navigation) = weak.upgrade() {
                navigation.go(Page::Settings);
            }
        })
        .build();
    window.add_action_entries([open_settings]);
    let mut timelines = vec![view.clone()];
    if let (Some(context), Some(pages)) = (&context, &pages) {
        let person = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        person.append(&pages.person.widget);
        pages.person.widget.set_hexpand(true);
        stack.add_named(&pages.overview.widget, Some(Page::People.name()));
        stack.add_named(&person, Some("person"));
        stack.add_named(&pages.group.widget, Some(Page::Group(GroupId(0)).name()));
        add_photo_menu(&view, &photos, Rc::downgrade(&navigation));
        add_photo_menu(&pages.person.timeline, &person, Rc::downgrade(&navigation));
        open_on_activation(&pages.person.timeline, Rc::downgrade(&navigation));
        timelines.push(pages.person.timeline.clone());

        // A face opens its photo in the faces mode, among the photos of
        // the faces around it.
        let weak = Rc::downgrade(&navigation);
        let all = Rc::clone(&items);
        context.set_open_photos(move |ids, item| {
            let Some(navigation) = weak.upgrade() else {
                return;
            };
            let all = all.borrow();
            let by_id: HashMap<ItemId, &TimelineItem> =
                all.iter().map(|item| (item.id, item)).collect();
            let photos: Vec<TimelineItem> = ids
                .iter()
                .filter_map(|id| by_id.get(id).map(|item| (*item).clone()))
                .collect();
            drop(by_id);
            drop(all);
            if let Some(index) = photos.iter().position(|photo| photo.id == item) {
                navigation.open(photos, index, None, true);
            }
        });

        let weak = Rc::downgrade(&navigation);
        context.set_navigate(move |page| {
            if let Some(navigation) = weak.upgrade() {
                navigation.go(page);
            }
        });
        watch_people(&navigation, context, pages, &settings);
    }

    open_on_activation(&view, Rc::downgrade(&navigation));
    let weak = Rc::downgrade(&navigation);
    header.back.connect_clicked(move |_| {
        if let Some(navigation) = weak.upgrade() {
            navigation.back();
        }
    });
    let weak = Rc::downgrade(&navigation);
    viewer.connect_back(move || {
        if let Some(navigation) = weak.upgrade() {
            navigation.back();
        }
    });
    let weak = Rc::downgrade(&navigation);
    viewer.connect_closing(move || {
        if let Some(navigation) = weak.upgrade() {
            navigation.viewer_closing();
        }
    });
    // Esc goes back, after whatever has focus: a popover, a dialog or an
    // entry takes it first.
    let weak = Rc::downgrade(&navigation);
    let escape = gtk::ShortcutController::new();
    escape.add_shortcut(gtk::Shortcut::new(
        gtk::ShortcutTrigger::parse_string("Escape"),
        Some(gtk::CallbackAction::new(move |_, _| {
            if let Some(navigation) = weak.upgrade() {
                navigation.back();
            }
            glib::Propagation::Stop
        })),
    ));
    window.add_controller(escape);
    let weak = Rc::downgrade(&navigation);
    sidebar.connect_activated(move |destination| {
        if let Some(navigation) = weak.upgrade() {
            navigation.go_top(match destination {
                Destination::Photos => Page::Photos,
                Destination::People => Page::People,
            });
        }
    });
    for (style, button) in &header.styles {
        let timelines = timelines.clone();
        let style = *style;
        button.connect_toggled(move |button| {
            if button.is_active() {
                for view in &timelines {
                    view.set_style(style);
                }
            }
        });
    }
    header.tile_size.connect_value_changed(move |scale| {
        for view in &timelines {
            view.set_tile_size(scale.value() as f32);
        }
    });
    let sidebar_widget = sidebar.widget.clone();
    header.sidebar_toggle.connect_toggled(move |toggle| {
        sidebar_widget.set_visible(toggle.is_active());
    });
    // The window owns the navigation; the widgets' handlers refer to it
    // weakly.
    let owned = RefCell::new(Some(navigation));
    window.connect_destroy(move |_| {
        owned.take();
    });

    // The timeline arrives from the source's own threads; the window is
    // up meanwhile. It arrives again whenever it changes.
    glib::spawn_future_local(async move {
        loop {
            let timeline = match source.timeline().await {
                Ok(timeline) => timeline,
                Err(error) => {
                    let message = gtk::Label::new(Some(&error));
                    message.set_wrap(true);
                    message.set_margin_top(top_inset as i32);
                    scroller.set_child(Some(&message));
                    scrubber.set_visible(false);
                    break;
                }
            };
            let videos = timeline
                .iter()
                .filter(|item| matches!(item.kind, MediaKind::Video { .. }))
                .count();
            sidebar.set_counts(timeline.len() - videos, videos);
            let count = timeline.len();
            items.replace(timeline.clone());
            view.set_items(timeline);
            glister_profiler::profile_mark!(origin, "timeline: {count} items received");
        }
    });
    window
}

/// Reads whether People is on, then follows People's changes: the scan's
/// progress, and the data shown.
fn watch_people(
    navigation: &Rc<Navigation>,
    context: &Rc<PeopleContext>,
    pages: &Rc<PeoplePages>,
    settings: &Rc<SettingsPage>,
) {
    let navigation = Rc::downgrade(navigation);
    let (context, pages, settings) = (Rc::clone(context), Rc::clone(pages), Rc::clone(settings));
    glib::spawn_future_local(async move {
        let on = match context.source.enabled().await {
            Ok(on) => on,
            Err(error) => {
                context.notifications.show(&error);
                false
            }
        };
        settings.set_enabled(on);
        settings.set_status(&context);
        if let Some(navigation) = navigation.upgrade() {
            navigation.set_enabled(on);
        }
        loop {
            context.source.changed().await;
            pages.show_status();
            settings.set_status(&context);
            if let Some(navigation) = navigation.upgrade() {
                navigation.refresh();
            } else {
                break;
            }
            glib::timeout_future(PEOPLE_READ_PAUSE).await;
        }
    });
}
