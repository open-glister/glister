// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Correcting many faces in a row on a person's page: the grid, its
//! selection and its place stay as they are while earlier corrections are
//! stored and the machine recomputes, which may take seconds in a large
//! library.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};

use gtk::{gdk, glib, prelude::*};

use super::{
    SmallLibrary, button_labelled, descendants, generate_items, header_button, open_people,
    run_for, settle, test_application, wait_until,
};
use crate::{
    people_source::{
        FaceBox, FaceId, FaceInfo, FaceRef, Group, GroupId, PeopleChange, PeopleOverview,
        PeopleSource, Person, PersonId, ScanStatus,
    },
    source::{ItemId, LocalFuture, TimelineItem},
};

const PERSON: PersonId = PersonId(1);

/// One person with many faces the machine gave them, many unnamed groups,
/// and a recompute that lands `recompute` after each change is stored.
struct ManyFaces {
    people: RefCell<Vec<Person>>,
    groups: RefCell<Vec<Group>>,
    faces: Rc<RefCell<Vec<FaceInfo>>>,
    changes: Rc<RefCell<Vec<PeopleChange>>>,
    recompute: Duration,
    /// Recomputes started and not landed yet.
    recomputing: Rc<Cell<u32>>,
    changed: (async_channel::Sender<()>, async_channel::Receiver<()>),
    /// How long the overview takes to read.
    slow_overview: Cell<Duration>,
}

impl ManyFaces {
    fn new(items: &[TimelineItem], faces: usize, groups: usize, recompute: Duration) -> Self {
        let face = |index: usize| FaceRef {
            id: FaceId(index as u64 + 1),
            item: items[index % items.len()].id,
            bounds: FaceBox {
                x: 0.4,
                y: 0.3,
                width: 0.2,
                height: 0.3,
            },
        };
        let infos: Vec<FaceInfo> = (0..faces)
            .map(|index| FaceInfo {
                face: face(index),
                ignored: false,
                person: Some((PERSON, false)),
            })
            .collect();
        let people = vec![Person {
            id: PERSON,
            name: "Ada".to_owned(),
            hidden: false,
            photos: faces as u64,
            cover: Some(infos[0].face),
            cover_chosen: false,
        }];
        let groups = (0..groups)
            .map(|index| Group {
                id: GroupId(index as u64 + 1),
                faces: 3,
                cover: face(faces + index),
                suggestion: None,
            })
            .collect();
        Self {
            people: RefCell::new(people),
            groups: RefCell::new(groups),
            faces: Rc::new(RefCell::new(infos)),
            changes: Rc::default(),
            recompute,
            recomputing: Rc::default(),
            changed: async_channel::unbounded(),
            slow_overview: Cell::new(Duration::ZERO),
        }
    }
}

fn ready<T: 'static>(value: T) -> LocalFuture<T> {
    Box::pin(std::future::ready(value))
}

impl PeopleSource for ManyFaces {
    fn enabled(&self) -> LocalFuture<Result<bool, String>> {
        ready(Ok(true))
    }

    fn set_enabled(&self, _enabled: bool) -> LocalFuture<Result<(), String>> {
        ready(Ok(()))
    }

    fn delete_all(&self) -> LocalFuture<Result<(), String>> {
        ready(Ok(()))
    }

    fn changed(&self) -> LocalFuture<()> {
        let changed = self.changed.1.clone();
        Box::pin(async move {
            if changed.recv().await.is_err() {
                std::future::pending::<()>().await;
            }
        })
    }

    fn scan_status(&self) -> ScanStatus {
        ScanStatus::Done
    }

    fn overview(&self) -> LocalFuture<Result<PeopleOverview, String>> {
        let overview = PeopleOverview {
            people: self.people.borrow().clone(),
            groups: self.groups.borrow().clone(),
        };
        let slow = self.slow_overview.get();
        Box::pin(async move {
            if !slow.is_zero() {
                glib::timeout_future(slow).await;
            }
            Ok(overview)
        })
    }

    fn person_items(&self, _person: PersonId) -> LocalFuture<Result<Vec<ItemId>, String>> {
        let items = self
            .faces
            .borrow()
            .iter()
            .map(|face| face.face.item)
            .collect();
        ready(Ok(items))
    }

    fn person_faces(&self, _person: PersonId) -> LocalFuture<Result<Vec<FaceInfo>, String>> {
        ready(Ok(self.faces.borrow().clone()))
    }

    fn group_faces(&self, _group: GroupId) -> LocalFuture<Result<Vec<FaceInfo>, String>> {
        ready(Ok(Vec::new()))
    }

    fn item_faces(&self, _item: ItemId) -> LocalFuture<Result<Vec<FaceInfo>, String>> {
        ready(Ok(Vec::new()))
    }

    fn face_image(&self, _face: FaceRef) -> LocalFuture<Option<gdk::Texture>> {
        let texture = gdk::MemoryTexture::new(
            2,
            2,
            gdk::MemoryFormat::R8g8b8,
            &glib::Bytes::from_owned(vec![128u8; 12]),
            6,
        );
        ready(Some(texture.upcast()))
    }

    /// Stored at once, as the user's fact; the recompute lands later.
    fn change(&self, change: PeopleChange) -> LocalFuture<Result<(), String>> {
        if let PeopleChange::Assign { faces, person } = &change {
            for info in self.faces.borrow_mut().iter_mut() {
                if faces.contains(&info.face.id) {
                    info.person = Some((*person, true));
                }
            }
        }
        self.changes.borrow_mut().push(change);
        let _ = self.changed.0.send_blocking(());
        self.recomputing.set(self.recomputing.get() + 1);
        let (changed, recomputing) = (self.changed.0.clone(), Rc::clone(&self.recomputing));
        glib::timeout_add_local_once(self.recompute, move || {
            recomputing.set(recomputing.get() - 1);
            let _ = changed.send_blocking(());
        });
        ready(Ok(()))
    }
}

/// The main window over `items`, with `people`.
fn window_of(
    items: Vec<TimelineItem>,
    people: Rc<ManyFaces>,
) -> (gtk::ApplicationWindow, gtk::Widget) {
    crate::style::install();
    let window = crate::main_window::build(
        &test_application(),
        Rc::new(SmallLibrary::new(items)),
        Some(people),
        None,
        None,
    );
    window.present();
    settle();
    let root = window.clone().upcast::<gtk::Widget>();
    (window, root)
}

/// Opens Ada's faces, scrolled halfway down: their grid, its selection,
/// and its scroll position.
fn open_adas_faces(root: &gtk::Widget) -> (gtk::SelectionModel, gtk::Adjustment) {
    open_people(root);
    button_labelled(root, "Ada").expect("Ada").emit_clicked();
    run_for(Duration::from_millis(150));
    descendants::<gtk::ToggleButton>(root)
        .into_iter()
        .find(|button| button.is_drawable() && button.label().as_deref() == Some("Faces"))
        .expect("the faces toggle")
        .set_active(true);
    run_for(Duration::from_millis(300));
    let grid = descendants::<gtk::GridView>(root)
        .into_iter()
        .find(|grid| grid.is_drawable() && grid.has_css_class("face-grid"))
        .expect("Ada's faces");
    let place = grid
        .parent()
        .and_downcast::<gtk::ScrolledWindow>()
        .expect("the grid's scroller")
        .vadjustment();
    place.set_value(place.upper() / 2.0);
    run_for(Duration::from_millis(200));
    (grid.model().expect("a selection"), place)
}

/// Selects the faces at `positions`, adding to the selection.
fn select(model: &gtk::SelectionModel, positions: std::ops::Range<u32>) {
    for position in positions {
        model.select_item(position, false);
    }
    run_for(Duration::from_millis(50));
}

fn faces_of(change: &PeopleChange) -> Vec<FaceId> {
    match change {
        PeopleChange::Assign { faces, .. } => faces.clone(),
        _ => Vec::new(),
    }
}

/// Issue #56 from the window: confirming faces while the machine still
/// recomputes after an earlier correction. Each correction is taken at
/// once; the grid keeps its place, its selection and the faces that did
/// not change.
#[gtk::test]
fn confirming_again_while_the_machine_recomputes() {
    let items = generate_items(300, 7);
    let people = Rc::new(ManyFaces::new(&items, 300, 50, Duration::from_secs(2)));
    let (window, root) = window_of(items, Rc::clone(&people));
    let (model, place) = open_adas_faces(&root);
    let halfway = place.value();
    assert!(halfway > 0.0, "scrolled");
    let untouched = model.item(0).expect("a face");

    select(&model, 150..153);
    header_button(&root, "Confirm")
        .expect("Confirm")
        .emit_clicked();
    run_for(Duration::from_millis(150));
    assert_eq!(people.changes.borrow().len(), 1);
    assert_eq!(people.recomputing.get(), 1, "the machine is still at it");
    let face_at = |position: u32| {
        let face = model.item(position).and_downcast::<glib::BoxedAnyObject>();
        *face.expect("a face").borrow::<FaceInfo>()
    };
    let confirmed = |position: u32| face_at(position).person;
    assert_eq!(confirmed(151), Some((PERSON, true)), "shown confirmed");
    assert_eq!(
        model.item(0).as_ref(),
        Some(&untouched),
        "the other faces stay"
    );
    assert_eq!(model.selection().size(), 3);
    assert_eq!(place.value(), halfway);

    // More faces, confirmed before the recompute is done.
    select(&model, 160..163);
    assert_eq!(model.selection().size(), 6);
    header_button(&root, "Confirm")
        .expect("Confirm")
        .emit_clicked();
    run_for(Duration::from_millis(150));
    assert_eq!(people.recomputing.get(), 2);
    let changes = people.changes.borrow().clone();
    assert_eq!(changes.len(), 2, "taken at once");
    assert!(faces_of(&changes[1]).contains(&face_at(161).face.id));
    // Shown at the next read, at most half a second after the last one.
    run_for(Duration::from_millis(500));
    assert_eq!(people.recomputing.get(), 2);
    assert_eq!(confirmed(161), Some((PERSON, true)));

    // Once the machine is done, everything is where the user left it.
    // Read again once the pause after the last read is over.
    wait_until("the recomputes", Duration::from_secs(5), || {
        people.recomputing.get() == 0
    });
    run_for(crate::main_window::PEOPLE_READ_PAUSE);
    settle();
    assert_eq!(model.selection().size(), 6);
    assert_eq!(model.item(0).as_ref(), Some(&untouched));
    assert_eq!(place.value(), halfway);
    window.close();
    settle();
}

/// The longest the main loop went without running a 2 ms timer, while
/// `duration` passes.
fn longest_stall(duration: Duration) -> Duration {
    let last = Rc::new(Cell::new(Instant::now()));
    let longest = Rc::new(Cell::new(Duration::ZERO));
    let (tick_last, tick_longest) = (Rc::clone(&last), Rc::clone(&longest));
    let tick = glib::timeout_add_local(Duration::from_millis(2), move || {
        let now = Instant::now();
        tick_longest.set(tick_longest.get().max(now - tick_last.get()));
        tick_last.set(now);
        glib::ControlFlow::Continue
    });
    run_for(duration);
    tick.remove();
    longest.get()
}

/// How long the main loop stalls as People is read again after each
/// correction, at 3,000 faces of one person and 2,000 unnamed groups. Run
/// with:
///
/// ```sh
/// tools/isolated cargo test --release -p glister-ui-gtk --lib -- --ignored --nocapture \
///     main_loop_while_confirming
/// ```
#[gtk::test]
#[ignore = "a measurement"]
fn main_loop_while_confirming_at_scale() {
    glister_profiler::enable();
    let items = generate_items(3_000, 7);
    let people = Rc::new(ManyFaces::new(&items, 3_000, 2_000, Duration::from_secs(2)));
    let (window, root) = window_of(items, Rc::clone(&people));
    let (model, _) = open_adas_faces(&root);
    let mut stalls = Vec::new();
    for round in 0..3 {
        let first = 1_400 + 10 * round;
        select(&model, first..first + 5);
        header_button(&root, "Confirm")
            .expect("Confirm")
            .emit_clicked();
        stalls.push(longest_stall(Duration::from_millis(800)));
    }
    // The recomputes land.
    stalls.push(longest_stall(Duration::from_millis(2_500)));
    let shown: Vec<String> = stalls
        .iter()
        .map(|stall| format!("{:.0}", stall.as_secs_f64() * 1000.0))
        .collect();
    println!(
        "longest main loop stall after each confirm, then the recomputes (ms): {}",
        shown.join(", ")
    );
    window.close();
    settle();
}

/// The first person named shows as a card under a "People" heading, laid
/// out as the groups' cards are, even when the page showed before its
/// first read came: empty, with the box for the people's cards in it
/// (issue #150).
#[gtk::test]
fn the_first_person_named_gets_a_card_laid_out() {
    let items = generate_items(20, 7);
    let people = Rc::new(ManyFaces::new(&items, 6, 6, Duration::ZERO));
    let ada = people.people.borrow_mut().remove(0);
    people.slow_overview.set(Duration::from_millis(150));
    let (window, root) = window_of(items, Rc::clone(&people));
    open_people(&root);
    let cards = || -> Vec<gtk::Button> {
        descendants::<gtk::Button>(&root)
            .into_iter()
            .filter(|button| button.is_drawable() && button.has_css_class("person-card"))
            .collect()
    };
    run_for(Duration::from_millis(600));
    people.slow_overview.set(Duration::ZERO);
    assert!(button_labelled(&root, "Ada").is_none());
    let size = cards().pop().map(|group| (group.width(), group.height()));
    let size = size.expect("a group's card");
    assert!(size.0 >= 128 && size.1 >= 128, "{size:?}");

    // A group is named: it is a person now.
    people.groups.borrow_mut().remove(0);
    people.people.borrow_mut().push(ada);
    people.changed.0.send_blocking(()).expect("People changed");
    run_for(Duration::from_millis(700));
    assert_eq!(cards().len(), 6);
    let card = button_labelled(&root, "Ada").expect("Ada's card");
    assert_eq!((card.width(), card.height()), size);
    // In the page, above the groups, not over them.
    let page = card
        .ancestor(gtk::ScrolledWindow::static_type())
        .expect("the page");
    let bounds = |card: &gtk::Button| card.compute_bounds(&page).expect("the card's place");
    let named = bounds(&card);
    assert!(named.x() >= 24.0, "{named:?}");
    for group in cards().iter().filter(|group| **group != card) {
        let unnamed = bounds(group);
        assert!(
            named.y() + named.height() <= unnamed.y(),
            "{named:?} {unnamed:?}"
        );
    }
    let title = descendants::<gtk::Label>(card.upcast_ref())
        .into_iter()
        .find(|label| label.label() == "Ada")
        .expect("the name");
    assert!(!title.layout().is_ellipsized());
    window.close();
    settle();
}
