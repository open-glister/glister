// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! What the People views need from a library: people and unnamed groups,
//! their faces, face crops, the scan's progress, and the user's changes.
//! The application implements [`PeopleSource`] over the library store and
//! the face scanner; as with [`crate::source::LibrarySource`], every method
//! returns a future the GTK main loop polls, and the work happens on other
//! threads.
//!
//! Changes go through [`PeopleSource::change`] and land as the user's own
//! facts: a running scan never undoes them. The future completes once the
//! change is stored, before the machine has recomputed its guesses, which
//! may take seconds; the interface stays usable meanwhile, and the
//! recompute shows through [`PeopleSource::changed`].

use gtk::gdk;

use crate::source::{ItemId, LocalFuture};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PersonId(pub u64);

/// An unnamed group of faces, made by the machine. Its id lasts while the
/// group stays mostly the same.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct GroupId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FaceId(pub u64);

/// A box in a picture, as fractions (0 to 1) of the picture as displayed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FaceBox {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// A face, and the photo it is in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FaceRef {
    pub id: FaceId,
    pub item: ItemId,
    pub bounds: FaceBox,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Person {
    pub id: PersonId,
    pub name: String,
    pub hidden: bool,
    /// Photos showing them.
    pub photos: u64,
    /// The face that stands for them.
    pub cover: Option<FaceRef>,
    /// The user chose `cover` as their main face; else it is chosen
    /// automatically.
    pub cover_chosen: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub id: GroupId,
    pub faces: u64,
    pub cover: FaceRef,
    /// "Is this X?"
    pub suggestion: Option<PersonId>,
}

/// Everyone, the most photographed first, then the unnamed groups, the
/// largest first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PeopleOverview {
    pub people: Vec<Person>,
    pub groups: Vec<Group>,
}

impl PeopleOverview {
    pub fn person(&self, id: PersonId) -> Option<&Person> {
        self.people.iter().find(|person| person.id == id)
    }
}

/// A face with what is known of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FaceInfo {
    pub face: FaceRef,
    /// The user ignored it: a stranger.
    pub ignored: bool,
    /// Who it is, and whether the user said so (else the machine guessed).
    pub person: Option<(PersonId, bool)>,
}

/// What the face scanner is doing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ScanStatus {
    /// People is off.
    #[default]
    Off,
    /// Every photo is scanned.
    Done,
    Scanning {
        scanned: usize,
        total: usize,
        /// Paused because the computer runs on battery.
        paused: bool,
    },
    /// It stopped on an error.
    Failed(String),
}

/// A change the user makes. Faces are those the user saw: a change to a
/// face that a scan removed meanwhile fails and changes nothing.
#[derive(Clone, Debug, PartialEq)]
pub enum PeopleChange {
    /// These faces are a new person, named `name`.
    Name {
        faces: Vec<FaceId>,
        name: String,
    },
    /// These faces are `person`: naming, "Yes" to "Is this X?", moving.
    Assign {
        faces: Vec<FaceId>,
        person: PersonId,
    },
    /// These faces are not `person`: "Not X", "No" to "Is this X?".
    Reject {
        faces: Vec<FaceId>,
        person: PersonId,
    },
    NotAFace(Vec<FaceId>),
    /// Real faces of strangers, left unnamed and out of the groups.
    Ignore(Vec<FaceId>),
    /// Undoes [`PeopleChange::Ignore`].
    Restore(Vec<FaceId>),
    /// `from`'s faces become `into`'s, and `from` is gone. No undo.
    Merge {
        from: PersonId,
        into: PersonId,
    },
    Rename {
        person: PersonId,
        name: String,
    },
    Hide {
        person: PersonId,
        hidden: bool,
    },
    /// `face` stands for `person` in People, which says it is them; `None`
    /// goes back to the automatic choice.
    MainFace {
        person: PersonId,
        face: Option<FaceId>,
    },
    /// A face the scanner missed, drawn by the user in the photo `item`.
    Draw {
        item: ItemId,
        bounds: FaceBox,
    },
}

/// The library's people, as the user interface sees them.
pub trait PeopleSource {
    /// Whether People is on.
    fn enabled(&self) -> LocalFuture<Result<bool, String>>;

    /// Turns People on, which starts the scan, or off.
    fn set_enabled(&self, enabled: bool) -> LocalFuture<Result<(), String>>;

    /// Deletes every face, person, correction and face crop, and turns
    /// People off.
    fn delete_all(&self) -> LocalFuture<Result<(), String>>;

    /// Completes at the next change of People's data or of the scan's
    /// status. One caller listens.
    fn changed(&self) -> LocalFuture<()>;

    /// What the face scanner is doing now.
    fn scan_status(&self) -> ScanStatus;

    fn overview(&self) -> LocalFuture<Result<PeopleOverview, String>>;

    /// The photos showing `person`.
    fn person_items(&self, person: PersonId) -> LocalFuture<Result<Vec<ItemId>, String>>;

    /// The faces shown as `person`, newest photo first.
    fn person_faces(&self, person: PersonId) -> LocalFuture<Result<Vec<FaceInfo>, String>>;

    /// The faces of an unnamed group, newest photo first.
    fn group_faces(&self, group: GroupId) -> LocalFuture<Result<Vec<FaceInfo>, String>>;

    /// The faces in the photo `item`, those ignored included.
    fn item_faces(&self, item: ItemId) -> LocalFuture<Result<Vec<FaceInfo>, String>>;

    /// A square crop around `face`, sharp up to 128 logical pixels at
    /// scale 2, made from the original and kept in a cache; `None` if it
    /// cannot be made. Dropping the future cancels the request.
    fn face_image(&self, face: FaceRef) -> LocalFuture<Option<gdk::Texture>>;

    /// Stores `change`. Completes once stored, or with an error to show.
    fn change(&self, change: PeopleChange) -> LocalFuture<Result<(), String>>;
}
