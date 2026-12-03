// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The main window: the sidebar and the page shown, with the frosted
//! header and notes floating over their top and bottom. The pages are the
//! timeline, People and its people and groups, the settings, and the
//! Shotwell import, which an empty library opens. The viewer opens over
//! them, from a timeline or a face.
//!
//! Going back is one path, for Esc and the back buttons alike: out of the
//! viewer's faces mode, out of the viewer, then to the previous page. On a
//! page reached from the sidebar, there is nowhere to go back to. Popovers
//! and dialogs take Esc first, to close themselves; then a selection takes
//! it, to clear itself.
//!
//! The timeline shown (Photos, or a person's photos) has the window's
//! selection actions ([`SelectionActions`]): in the header while something
//! is selected, and in the menu of a secondary click on a picture.
//! "Change date and time…" also works on the picture the viewer shows,
//! from its header or Ctrl+Shift+D.

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    rc::{Rc, Weak},
    time::{Duration, Instant},
};

use gtk::{gio, glib, prelude::*};

use crate::{
    date_dialog, frame_profile,
    glass::{GlassFrame, Pane},
    header::{DEFAULT_STYLE, HEADER_HEIGHT, Header, set_view_controls},
    header_actions::HeaderActions,
    import_page::ImportPage,
    notifications::{NOTE_RADIUS, Notifications},
    people_pages::{PeopleContext, PeoplePages},
    people_source::{GroupId, PeopleSource, PersonId},
    scrubber::YearScrubber,
    selection_actions::{self, Action, Selected, SelectionActions},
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
    Import,
}

impl Page {
    fn name(self) -> &'static str {
        match self {
            Page::Photos => "photos",
            Page::People => "people",
            Page::Person(_) => "person",
            Page::Group(_) => "group",
            Page::Settings => "settings",
            Page::Import => "import",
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
    /// The header's slot for the page's controls.
    view_controls: gtk::Box,
    timeline_controls: gtk::Box,
    sidebar: Rc<Sidebar>,
    people: Option<Rc<PeoplePages>>,
    import: Rc<ImportPage>,
    viewer: Rc<Viewer>,
    /// The Photos timeline.
    photos: TimelineView,
    selection: SelectionActions,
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
    source: Rc<dyn LibrarySource>,
    notifications: Notifications,
    /// How "Change date and time…" opens: as last used.
    date_mode: Rc<Cell<date_dialog::Mode>>,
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
        self.update_selection();
    }

    /// The viewer is closing: the window is usable again, and the focus
    /// returns where the viewer was opened from.
    fn viewer_closing(&self) {
        self.header.set_visible(true);
        self.content.set_can_focus(true);
        self.update_selection();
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
        // A person's Photos/Faces switch comes first, then the thumbnail
        // controls, the most permanent, next to the menu. With a person's
        // faces those hide and the switch moves right (maintainer's choice).
        let mut controls: Vec<gtk::Widget> = Vec::new();
        let title = match (page, &self.people) {
            (Page::Photos, _) => "Photos".to_owned(),
            (Page::Settings, _) => "Settings".to_owned(),
            (Page::Import, _) => {
                actions = self.import.header_items();
                self.import.opened();
                "Import from Shotwell".to_owned()
            }
            (_, Some(people)) => {
                people.open(page);
                match page {
                    Page::Person(_) => {
                        actions = people.person.header_items(self.selection.header_items());
                        controls.push(people.person.view_switch());
                        controls.push(self.timeline_controls.clone().upcast());
                        timeline = !people.person.showing_faces();
                    }
                    Page::Group(_) => actions = people.group.header_items(),
                    _ => {}
                }
                people.title(page)
            }
            (_, None) => "People".to_owned(),
        };
        if page == Page::Photos {
            actions = self.selection.header_items();
            controls.push(self.timeline_controls.clone().upcast());
        }
        self.actions.set_items(actions);
        set_view_controls(&self.view_controls, &controls);
        self.title.set_label(&title);
        self.timeline_controls.set_visible(timeline);
        self.stack.set_visible_child_name(page.name());
        self.sidebar.select(match page {
            Page::Photos => Some(Destination::Photos),
            Page::Settings | Page::Import => None,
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

    /// The timeline shown, if any, and not under the viewer: Photos, or a
    /// person's photos.
    fn shown_timeline(&self) -> Option<TimelineView> {
        if self.viewer.is_open() {
            return None;
        }
        let person = self.people.as_ref().map(|people| &people.person.timeline);
        std::iter::once(&self.photos)
            .chain(person)
            .find(|view| view.is_mapped())
            .cloned()
    }

    /// The selection actions follow the selection of the timeline shown.
    fn update_selection(&self) {
        let selected = self.shown_timeline().map(|view| Selected {
            count: view.selection_count(),
            total: view.item_count(),
            single: view.single_selected().map(|(_, item)| item),
            people: self.enabled.get(),
        });
        self.selection.update(selected.as_ref());
    }

    /// Clears the selection of the timeline shown. Whether it had one.
    fn clear_selection(&self) -> bool {
        self.shown_timeline()
            .is_some_and(|view| view.clear_selection())
    }

    /// Does `action` on the selection of the timeline shown.
    fn act(self: &Rc<Self>, action: Action) {
        let Some(view) = self.shown_timeline() else {
            return;
        };
        match action {
            Action::Open | Action::Faces => {
                if let Some((index, _)) = view.single_selected() {
                    self.open(
                        view.items(),
                        index as usize,
                        Some(&view),
                        action == Action::Faces,
                    );
                }
            }
            Action::ChangeDate => self.change_dates(view.selected_items()),
            Action::SelectAll => view.select_all(),
            Action::SelectNone => {
                view.clear_selection();
            }
        }
    }

    /// Opens "Change date and time…" for `items`, in timeline order, then
    /// changes them as the user chose. The timeline then reloads, with the
    /// selection kept, and the viewer shows the new date.
    fn change_dates(self: &Rc<Self>, items: Vec<TimelineItem>) {
        let Some(window) = self.stack.root().and_downcast::<gtk::Window>() else {
            return;
        };
        let navigation = Rc::downgrade(self);
        let changing = items.clone();
        let mode = Rc::clone(&self.date_mode);
        date_dialog::open(&window, items, mode, move |ids, change| {
            let Some(changes) = navigation
                .upgrade()
                .map(|navigation| navigation.source.change_dates(ids, change))
            else {
                return;
            };
            let (navigation, items) = (navigation.clone(), changing.clone());
            glib::spawn_future_local(async move {
                let changed = changes.await;
                let Some(navigation) = navigation.upgrade() else {
                    return;
                };
                match changed {
                    Ok(changed) => {
                        navigation.viewer.dates_changed(&changed);
                        let ids: HashSet<ItemId> = changed.iter().map(|(id, _)| *id).collect();
                        let items: Vec<TimelineItem> = items
                            .into_iter()
                            .filter(|item| ids.contains(&item.id))
                            .collect();
                        navigation
                            .notifications
                            .show(&date_dialog::changed_note(&items));
                    }
                    Err(error) => navigation.notifications.show(&error),
                }
            });
        });
    }

    /// People was turned on or off, or deleted.
    fn set_enabled(self: &Rc<Self>, on: bool) {
        self.enabled.set(on);
        self.viewer.set_people_enabled(on);
        self.update_selection();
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

/// Follows the selection of `view`, which `host` holds: the selection
/// actions apply to it while it is shown, and its pictures' menu lists
/// them, hanging from `host`.
fn follow_selection(view: &TimelineView, host: &gtk::Box, navigation: &Rc<Navigation>) {
    let update = {
        let navigation = Rc::downgrade(navigation);
        move |_: &TimelineView| {
            if let Some(navigation) = navigation.upgrade() {
                navigation.update_selection();
            }
        }
    };
    view.connect_selection_changed(update.clone());
    view.connect_map(update.clone());
    view.connect_unmap(update);
    let host = host.downgrade();
    let navigation = Rc::downgrade(navigation);
    view.connect_context_menu(move |view, x, y| {
        let (Some(host), Some(navigation)) = (host.upgrade(), navigation.upgrade()) else {
            return;
        };
        let Some(point) = view.compute_point(&host, &gtk::graphene::Point::new(x as f32, y as f32))
        else {
            return;
        };
        let menu = gtk::PopoverMenu::from_model(Some(&navigation.selection.menu));
        menu.set_has_arrow(false);
        menu.set_halign(gtk::Align::Start);
        menu.set_pointing_to(Some(&gtk::gdk::Rectangle::new(
            point.x() as i32,
            point.y() as i32,
            1,
            1,
        )));
        menu.set_parent(&host);
        menu.connect_closed(|menu| {
            let menu = menu.clone();
            glib::idle_add_local_once(move || menu.unparent());
        });
        menu.popup();
    });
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
    let import = ImportPage::new(source.clone(), &notifications, top_inset as i32);
    stack.add_named(&import.widget, Some(Page::Import.name()));
    let navigation = Rc::new_cyclic(|weak: &Weak<Navigation>| Navigation {
        stack: stack.clone(),
        back: header.back.clone(),
        title: header.title.clone(),
        actions: header.actions.clone(),
        view_controls: header.view_controls.clone(),
        timeline_controls: header.timeline_controls.clone(),
        sidebar: Rc::clone(&sidebar),
        people: pages.clone(),
        import: Rc::clone(&import),
        viewer: Rc::clone(&viewer),
        photos: view.clone(),
        selection: SelectionActions::new({
            let weak = weak.clone();
            move |action| {
                if let Some(navigation) = weak.upgrade() {
                    navigation.act(action);
                }
            }
        }),
        header: header.widget.clone().upcast(),
        content: pages_and_sidebar.clone().upcast(),
        return_focus: RefCell::default(),
        current: Cell::new(Page::Photos),
        history: RefCell::default(),
        enabled: Cell::new(false),
        source: source.clone(),
        notifications: notifications.clone(),
        date_mode: Rc::default(),
    });
    window.insert_action_group(selection_actions::GROUP, Some(&navigation.selection.group));
    navigation
        .actions
        .set_items(navigation.selection.header_items());
    follow_selection(&view, &photos, &navigation);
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
    let weak = Rc::downgrade(&navigation);
    let open_import = gio::ActionEntry::builder("import-shotwell")
        .activate(move |_: &gtk::ApplicationWindow, _, _| {
            if let Some(navigation) = weak.upgrade() {
                navigation.go(Page::Import);
            }
        })
        .build();
    window.add_action_entries([open_settings, open_import]);
    let weak = Rc::downgrade(&navigation);
    import.connect_show_photos(move || {
        if let Some(navigation) = weak.upgrade() {
            navigation.go_top(Page::Photos);
        }
    });
    let mut timelines = vec![view.clone()];
    if let (Some(context), Some(pages)) = (&context, &pages) {
        let person = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        person.append(&pages.person.widget);
        pages.person.widget.set_hexpand(true);
        stack.add_named(&pages.overview.widget, Some(Page::People.name()));
        stack.add_named(&person, Some("person"));
        stack.add_named(&pages.group.widget, Some(Page::Group(GroupId(0)).name()));
        follow_selection(&pages.person.timeline, &person, &navigation);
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
    viewer.connect_change_date(move |item| {
        if let Some(navigation) = weak.upgrade() {
            navigation.change_dates(vec![item]);
        }
    });
    let weak = Rc::downgrade(&navigation);
    viewer.connect_closing(move || {
        if let Some(navigation) = weak.upgrade() {
            navigation.viewer_closing();
        }
    });
    // Esc clears the selection, else goes back, after whatever has focus:
    // a popover, a dialog or an entry takes it first.
    let weak = Rc::downgrade(&navigation);
    let shortcuts = gtk::ShortcutController::new();
    shortcuts.add_shortcut(gtk::Shortcut::new(
        gtk::ShortcutTrigger::parse_string("Escape"),
        Some(gtk::CallbackAction::new(move |_, _| {
            if let Some(navigation) = weak.upgrade()
                && !navigation.clear_selection()
            {
                navigation.back();
            }
            glib::Propagation::Stop
        })),
    ));
    // Ctrl+Shift+D changes the date of the picture the viewer shows, else
    // of the selection.
    let weak = Rc::downgrade(&navigation);
    shortcuts.add_shortcut(gtk::Shortcut::new(
        Action::ChangeDate
            .accel()
            .and_then(gtk::ShortcutTrigger::parse_string),
        Some(gtk::CallbackAction::new(move |_, _| {
            let Some(navigation) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if let Some(item) = navigation
                .viewer
                .current()
                .filter(|_| navigation.viewer.is_open())
            {
                navigation.change_dates(vec![item]);
                glib::Propagation::Stop
            } else if navigation.selection.activate(Action::ChangeDate) {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        })),
    ));
    window.add_controller(shortcuts);
    // Ctrl+A selects every picture of the timeline shown. It comes before
    // whatever has focus, as the sidebar's list would take it, except for
    // a text field, where it selects the text.
    let weak = Rc::downgrade(&navigation);
    let select_all = gtk::ShortcutController::new();
    select_all.set_propagation_phase(gtk::PropagationPhase::Capture);
    select_all.add_shortcut(gtk::Shortcut::new(
        gtk::ShortcutTrigger::parse_string("<Control>a"),
        Some(gtk::CallbackAction::new(move |window, _| {
            let in_text = window
                .root()
                .and_then(|root| root.focus())
                .is_some_and(|focus| focus.is::<gtk::Editable>());
            match weak.upgrade() {
                Some(navigation)
                    if !in_text && navigation.selection.activate(Action::SelectAll) =>
                {
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            }
        })),
    ));
    window.add_controller(select_all);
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
    let first_run = Rc::downgrade(&navigation);
    let owned = RefCell::new(Some(navigation));
    window.connect_destroy(move |_| {
        owned.take();
    });

    // The timeline arrives from the source's own threads; the window is
    // up meanwhile. It arrives again whenever it changes. A library with
    // no item, not even in the Trash, opens the Shotwell import, which
    // says what it found or where it looked.
    glib::spawn_future_local(async move {
        let mut first = true;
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
            // A person's photos are taken from the timeline: they follow it.
            if let Some(navigation) = first_run.upgrade()
                && navigation.current.get().is_people()
            {
                navigation.refresh();
            }
            glister_profiler::profile_mark!(origin, "timeline: {count} items received");
            if std::mem::take(&mut first) && count == 0 {
                let (first_run, import, source) =
                    (first_run.clone(), Rc::clone(&import), Rc::clone(&source));
                glib::spawn_future_local(async move {
                    // An unreadable library said so on the timeline.
                    if source.is_empty().await != Ok(true) {
                        return;
                    }
                    import.search().await;
                    if let Some(navigation) = first_run.upgrade()
                        && navigation.current.get() == Page::Photos
                    {
                        navigation.go(Page::Import);
                    }
                });
            }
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
