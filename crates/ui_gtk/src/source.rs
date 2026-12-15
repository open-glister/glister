// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! What the user interface needs from a library: the timeline rows, the
//! facts the hover card shows, the labels the grid shows over a screenful
//! of thumbnails, thumbnails, full pictures, events, albums,
//! tags, the Trash, search, and the user's changes to favourites, hidden
//! items, events, albums, tags and the Trash. The application implements
//! [`LibrarySource`] over the library store, the thumbnail cache and the
//! originals;
//! `glister --demo` runs the interface over a synthetic library.
//!
//! Every method but [`LibrarySource::originals`] returns a future the GTK
//! main loop polls. An implementation does its disk, database and decode
//! work on its own threads and only completes the future on the main loop,
//! so the user interface never waits on it.

use std::{
    collections::HashSet,
    future::Future,
    path::PathBuf,
    pin::Pin,
    rc::Rc,
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};

use gtk::gdk;

/// A future polled on the GTK main loop.
pub type LocalFuture<T> = Pin<Box<dyn Future<Output = T>>>;

/// The library's identifier of a photo or video.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ItemId(pub u64);

/// The library's identifier of an album. A deleted album's id is never
/// used again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AlbumId(pub u64);

/// An album, as the sidebar lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Album {
    pub id: AlbumId,
    pub name: String,
    /// The search a smart album saves: its items are what the search
    /// finds each time it opens, and none are added or removed by hand.
    /// `None` for an album made by hand.
    pub query: Option<String>,
    /// The folder the sidebar shows it in, which is the name its albums
    /// share and nothing more; `None` at the top.
    pub folder: Option<String>,
}

/// The library's identifier of a tag. A deleted tag's id is never used
/// again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TagId(pub u64);

/// A tag, as the sidebar lists it: the tags come as a tree, each after the
/// tag it sits under.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tag {
    pub id: TagId,
    /// The tag it sits under; `None` at the top.
    pub parent: Option<TagId>,
    pub name: String,
    /// How many items have it, out of the Trash; its sub-tags' not
    /// counted.
    pub count: u32,
}

/// The library's identifier of an event.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EventId(pub u64);

/// An event, as the Events page lists it: over the items the timeline
/// shows, out of the Trash and not hidden. An event without any is not
/// listed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub id: EventId,
    /// `None` for an event never named: it shows its date.
    pub name: Option<String>,
    /// The key item the event records, shown or not: what undoes a new
    /// cover.
    pub key: Option<ItemId>,
    /// The item that stands for it: its key item while shown, else its
    /// earliest item shown.
    pub cover: ItemId,
    pub photos: u32,
    pub videos: u32,
    /// When its earliest item shown was captured: its date, and its year.
    pub start: LocalDateTime,
}

/// Which event items are in, and how events are named: what merging
/// events or moving items to a new one changes, and so what undoes and
/// redoes it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EventPlacement {
    /// Each item with its event; `None` for no event.
    pub items: Vec<(ItemId, Option<EventId>)>,
    /// Each event renamed with its name; `None` for unnamed.
    pub names: Vec<(EventId, Option<String>)>,
}

/// Events merged, or items moved to a new event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EventsChanged {
    /// The event the items are in now: the merged one, or the new one.
    pub event: EventId,
    /// What undoes it.
    pub before: EventPlacement,
    /// What redoes it.
    pub after: EventPlacement,
}

/// A deleted tag, with what brings it back as it was: its id, its place,
/// its items, and the Shotwell names that led to it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeletedTag {
    pub id: TagId,
    pub parent: Option<TagId>,
    pub name: String,
    pub items: Vec<ItemId>,
}

/// Where tags sit in the tree: what undoes or redoes a move.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TagPlacement {
    /// The tags to bring back first, each after the one it sits under:
    /// those the move made, or took away once left empty.
    pub restored: Vec<DeletedTag>,
    /// Each tag with the tag it goes under; `None` for the top.
    pub parents: Vec<(TagId, Option<TagId>)>,
}

/// Tags moved in the tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TagsMoved {
    /// What undoes it.
    pub before: TagPlacement,
    /// What redoes it.
    pub after: TagPlacement,
}

/// A change the user makes to the library, over a set of items at once.
/// Favourites, hidden items, events, albums, tags and the Trash live in the
/// library database: no change is written to the files, nor deletes one.
/// Tags edited also go to the files' XMP sidecars, beside them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LibraryChange {
    /// These items become favourites, or stop being ones.
    Favourite {
        items: Vec<ItemId>,
        favourite: bool,
    },
    /// These items are hidden, or shown again.
    Hidden {
        items: Vec<ItemId>,
        hidden: bool,
    },
    AddToAlbum {
        album: AlbumId,
        items: Vec<ItemId>,
    },
    /// These items leave the album; they stay in the library.
    RemoveFromAlbum {
        album: AlbumId,
        items: Vec<ItemId>,
    },
    RenameAlbum {
        album: AlbumId,
        name: String,
    },
    /// The album goes; its items stay in the library.
    DeleteAlbum(AlbumId),
    /// The event is named, or unnamed with `None`: it then shows its date.
    RenameEvent {
        event: EventId,
        name: Option<String>,
    },
    /// The item, one of the event's, stands for it; with `None`, its
    /// earliest item does.
    SetEventKey {
        event: EventId,
        item: Option<ItemId>,
    },
    /// Each item goes into its event, and each event takes its name: what
    /// undoes or redoes a merge or a move to a new event. Events are never
    /// deleted, so each is there to take its items back.
    PlaceInEvents(EventPlacement),
    /// The deleted album comes back with its id, name, query and folder,
    /// holding those of `items` still in the library: what undoes its
    /// deletion.
    RestoreAlbum {
        album: AlbumId,
        name: String,
        query: Option<String>,
        folder: Option<String>,
        items: Vec<ItemId>,
    },
    /// Each album goes in the folder beside it, or to the top with `None`:
    /// what moves albums in the sidebar, and what undoes it. A folder is
    /// there while an album is in it.
    PlaceAlbums(Vec<(AlbumId, Option<String>)>),
    AddTag {
        tag: TagId,
        items: Vec<ItemId>,
    },
    /// These items lose the tag; its sub-tags stay theirs.
    RemoveTag {
        tag: TagId,
        items: Vec<ItemId>,
    },
    RenameTag {
        tag: TagId,
        name: String,
    },
    /// The tag goes, with the tags under it; their items stay in the
    /// library.
    DeleteTag(TagId),
    /// Deleted tags come back as they were, holding those of their items
    /// still in the library: what undoes a deletion.
    RestoreTags(Vec<DeletedTag>),
    /// The tags to restore come back, then each tag goes under the tag
    /// beside it: what undoes or redoes [`LibrarySource::move_tags`]. A
    /// tag left with no tag under it and no item goes away.
    PlaceTags(TagPlacement),
    /// These items go to the Trash: out of every view but the Trash's,
    /// their files untouched.
    MoveToTrash(Vec<ItemId>),
    /// These items leave the Trash, back where they were.
    Restore(Vec<ItemId>),
    /// These items' originals are at these paths, inside the library
    /// folder: the library points at them. No file moves. A path another
    /// item holds is left to it. Unlike the other changes, the timeline
    /// is read again, with every thumbnail asked for again.
    Relink(Vec<(ItemId, PathBuf)>),
    /// These files, in the Trash, that replacements took the place of
    /// ([`LibrarySource::replace_file`]) become their items' files again,
    /// and their items' files take their place in the Trash: what undoes,
    /// or redoes, a replacement, and what restoring one does. Completes
    /// with those put back. The timeline is read again, with every
    /// thumbnail asked for again.
    PutBack(Vec<ItemId>),
}

/// Items whose original was found at another path
/// ([`LibrarySource::relink`]): where the library pointed before, and
/// where it points now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Relinked {
    pub before: Vec<(ItemId, PathBuf)>,
    pub after: Vec<(ItemId, PathBuf)>,
}

/// A photo in a group of copies, as Duplicates shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct DuplicateItem {
    pub id: ItemId,
    /// Where its original is.
    pub file: PathBuf,
    /// Its width and height in pixels as displayed, if known.
    pub pixel_size: Option<(u32, u32)>,
    /// Its file's size in bytes.
    pub file_size: u64,
    /// Its file format's short name: JPEG, PNG, Raw.
    pub format: String,
    /// Width over height as displayed.
    pub aspect_ratio: f32,
    /// What it holds that moving it to the Trash would lose, such as
    /// "Has a title or comment": Duplicates does not mark it for removal by
    /// itself. `None` when the kept photo gets all it holds.
    pub unmerged: Option<String>,
}

/// Copies of one picture ([`LibrarySource::duplicates`]): the item to keep
/// first, then the copies, best kept first.
#[derive(Clone, Debug, PartialEq)]
pub struct DuplicateGroup {
    pub items: Vec<DuplicateItem>,
}

/// One group's removal ([`LibrarySource::remove_duplicates`]): `remove`
/// go to the Trash, after what they hold merged into `keep`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DuplicateRemoval {
    pub keep: ItemId,
    pub remove: Vec<ItemId>,
}

/// What [`LibrarySource::remove_duplicates`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RemovedDuplicates {
    /// The items moved to the Trash.
    pub moved: Vec<ItemId>,
    /// Kept items that became favourites: a copy moved was one.
    pub favourites: Vec<ItemId>,
    /// Kept items that gained a tag from a copy moved.
    pub tagged: Vec<ItemId>,
    /// Kept items that joined an album a copy moved was in.
    pub in_albums: Vec<ItemId>,
    /// Kept items turned to show as a copy moved, rotated by the user, did.
    pub turned: Vec<ItemId>,
    /// Kept items that took the faces the user corrected in a copy moved.
    pub faces: Vec<ItemId>,
    /// Groups left as they were: their kept item is gone, or in the Trash.
    pub skipped: usize,
}

/// A video inside another file, such as the clip of a Motion Photo:
/// `length` bytes of `file`, from `offset`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmbeddedVideo {
    pub file: PathBuf,
    pub offset: u64,
    pub length: u64,
}

/// Whether an item is a photo or a video.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MediaKind {
    Photo,
    Video { duration: Duration },
}

/// A time on the wall clock of the place where an item was captured, as
/// EXIF records it: seconds since 1970-01-01 00:00 on that clock, with no
/// time zone. Grouping by month and showing the time must use this clock,
/// not the viewer's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LocalDateTime(pub i64);

/// A calendar date and time of day.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CivilDateTime {
    pub year: i32,
    /// 1 to 12.
    pub month: u32,
    /// 1 to 31.
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

const SECONDS_PER_DAY: i64 = 86_400;

impl LocalDateTime {
    /// The wall-clock time of a calendar date and time of day.
    pub fn from_civil(civil: CivilDateTime) -> Self {
        let days = days_from_civil(civil.year, civil.month, civil.day);
        Self(
            days * SECONDS_PER_DAY
                + i64::from(civil.hour) * 3600
                + i64::from(civil.minute) * 60
                + i64::from(civil.second),
        )
    }

    /// The calendar date and time of day.
    pub fn civil(self) -> CivilDateTime {
        let days = self.0.div_euclid(SECONDS_PER_DAY);
        let seconds = self.0.rem_euclid(SECONDS_PER_DAY) as u32;
        let (year, month, day) = civil_from_days(days);
        CivilDateTime {
            year,
            month,
            day,
            hour: seconds / 3600,
            minute: seconds / 60 % 60,
            second: seconds % 60,
        }
    }

    /// Days since 1970-01-01 on this clock.
    pub fn day_number(self) -> i64 {
        self.0.div_euclid(SECONDS_PER_DAY)
    }
}

/// Days since 1970-01-01 of a proleptic Gregorian date (Howard Hinnant's
/// `days_from_civil`).
fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let year = i64::from(year) - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month = i64::from(month);
    let day_of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// The date `days` after 1970-01-01 (Howard Hinnant's `civil_from_days`).
fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * month_index + 2) / 5 + 1) as u32;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    } as u32;
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year as i32, month, day)
}

/// How the capture date and time of a set of items change. A change
/// starts from each item's time on the timeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DateChange {
    /// Every item gets this date and time.
    Set(LocalDateTime),
    /// The item `reference` takes the time `to`, and every item moves by
    /// as much, so the set keeps its order and spacing. The library reads
    /// the reference's time as it is when it writes the change.
    Shift {
        reference: ItemId,
        to: LocalDateTime,
    },
    /// Every item gets this year and keeps its month, day and time of day.
    /// 29 February becomes 28 February in a common year.
    Year(i32),
}

/// An import into the library, named by the Unix second it started:
/// items imported together share it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ImportBatch(pub i64);

/// An item's capture time exactly as the library stores it: what undoing
/// or redoing a change of dates puts back. The interface reads only `id`;
/// it hands the rest back to the library untouched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StoredDate {
    pub id: ItemId,
    /// The wall-clock time with its UTC offset in seconds, when known;
    /// `None`: the item has no capture time, and shows its import time.
    pub captured: Option<(LocalDateTime, Option<i32>)>,
    /// The library's record of who set it.
    pub marks: u32,
}

/// What a change of dates did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DatesChanged {
    /// Each changed item with its new time.
    pub times: Vec<(ItemId, LocalDateTime)>,
    /// The changed items as they were: what undoes the change.
    pub before: Vec<StoredDate>,
    /// The changed items as the change left them: what redoes it.
    pub after: Vec<StoredDate>,
}

/// A WGS 84 position in decimal degrees, both numbers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Position {
    pub latitude: f64,
    pub longitude: f64,
}

/// Neither is ever NaN: a position equals itself.
impl Eq for Position {}

/// A place the items of a selection can be given: "Town, Region,
/// Country", and where it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaceChoice {
    pub label: String,
    pub position: Position,
}

/// What the map of "Set place…" draws: the outlines of the world,
/// absent when the map's file is not installed, and the towns of the
/// place index with the names of areas, absent when the index is not.
#[derive(Clone, Debug, Default)]
pub struct Atlas {
    pub outlines: Option<std::sync::Arc<glister_places::map::Outlines>>,
    pub names: Option<std::sync::Arc<glister_places::map::Names>>,
}

/// Where the items of a selection were taken, as "Set place…" needs it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SelectionPlaces {
    /// The items without a position.
    pub unlocated: Vec<ItemId>,
    /// How many of the others there are.
    pub located: usize,
    /// The places those were taken in, each with the position of one of
    /// them: the place most were taken in first.
    pub places: Vec<PlaceChoice>,
}

/// An item's position exactly as the library stores it: what undoing or
/// redoing a change of place puts back. The interface reads only `id`; it
/// hands the rest back to the library untouched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StoredPlace {
    pub id: ItemId,
    /// `None`: the item has no position.
    pub position: Option<Position>,
    /// The library's record of who set it.
    pub marks: u32,
}

/// What setting a place did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlacesChanged {
    /// The changed items as they were: what undoes the change.
    pub before: Vec<StoredPlace>,
    /// The changed items as the change left them: what redoes it.
    pub after: Vec<StoredPlace>,
}

/// A quarter turn of a picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Turn {
    /// Counter-clockwise.
    Left,
    /// Clockwise.
    Right,
}

/// What is done to a video, written in its file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VideoEdit {
    /// A quarter turn.
    Turn(Turn),
    /// Keeps what plays between the times `kept`, from its start, as
    /// chosen on its file `file`: a video holding another file by then
    /// is kept as it is.
    Trim {
        file: PathBuf,
        kept: std::ops::Range<Duration>,
    },
}

/// How the library shows a photo, exactly as it stores it: what undoing
/// or redoing a rotation puts back. The interface reads only `id`; it
/// hands the rest back to the library untouched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StoredOrientation {
    pub id: ItemId,
    /// The Exif orientation, 1 to 8.
    pub orientation: u8,
    /// The library's record of who set it.
    pub marks: u32,
}

/// What a rotation did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rotated {
    /// The rotated photos as they were: what undoes the rotation.
    pub before: Vec<StoredOrientation>,
    /// The rotated photos as the rotation left them: what redoes it.
    pub after: Vec<StoredOrientation>,
}

/// A photo's colour adjustments, as the Edit card sets them: its
/// sliders' values, every one at rest by default.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Colours {
    /// The levels: the black point and the white point, 0 to 255.
    pub black: u8,
    pub white: u8,
    /// The sliders: -100 to 100, 0 at rest.
    pub exposure: f32,
    pub contrast: f32,
    pub highlights: f32,
    pub shadows: f32,
    pub temperature: f32,
    pub tint: f32,
    pub saturation: f32,
}

impl Default for Colours {
    fn default() -> Self {
        Self {
            black: 0,
            white: 255,
            exposure: 0.0,
            contrast: 0.0,
            highlights: 0.0,
            shadows: 0.0,
            temperature: 0.0,
            tint: 0.0,
            saturation: 0.0,
        }
    }
}

/// A photo's edits made in Glister, exactly as the library stores them:
/// what undoing or redoing an edit puts back. The interface reads only
/// `id`; it hands the rest back to the library untouched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredEdits {
    pub id: ItemId,
    /// The edits, in the library's own form; `None` for none made in
    /// Glister.
    pub edits: Option<String>,
    /// The orientation they are shown in.
    pub orientation: StoredOrientation,
}

/// What an edit did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditsChanged {
    /// The photo as it was: what undoes the edit.
    pub before: StoredEdits,
    /// The photo as the edit left it: what redoes it.
    pub after: StoredEdits,
}

/// A rectangle as fractions of a picture's width and height.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FractionRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl FractionRect {
    /// The whole picture.
    pub const WHOLE: Self = Self {
        x: 0.0,
        y: 0.0,
        width: 1.0,
        height: 1.0,
    };
}

/// A photo's straightening and crop, on the photo as it is shown.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Crop {
    /// The straightening, clockwise, -15 to 15 degrees.
    pub degrees: f64,
    /// What is kept of the photo straightened by `degrees`, before any
    /// crop; `None` for all of it.
    pub rect: Option<FractionRect>,
    /// The size of the photo's stored pixels, which the library reads:
    /// the interface hands it back untouched.
    pub stored: (u32, u32),
}

/// The photo straightened by an angle, before any crop, as the crop mode
/// lays its box over it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CropFrame {
    /// Its width over its height: the photo's bounding box once turned.
    pub aspect: f64,
    /// The photo's corners in it, in order around, as fractions of its
    /// width and height: a crop stays inside them.
    pub corners: [(f64, f64); 4],
    /// The photo's width over its height, neither straightened nor
    /// cropped: the "Original" ratio.
    pub original_aspect: f64,
    /// Its height in the photo's pixels: how far a crop box may be off
    /// the corners once rounded to whole pixels.
    pub pixel_height: f64,
}

/// A red-eye fix: a disc of the photo's stored pixels, as the library
/// keeps it. The interface hands it back untouched, and asks the editor
/// where it shows ([`PhotoEditor::shown_eye`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StoredEye {
    pub x: i32,
    pub y: i32,
    /// At least 1.
    pub radius: i32,
}

/// A disc on the photo shown with every edit: its centre as fractions of
/// the photo's width and height, its radius as a fraction of its height.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShownEye {
    pub x: f64,
    pub y: f64,
    pub radius: f64,
}

/// A photo open in the Edit card, the crop mode or the red-eye mode. Its
/// pictures are rendered off the GTK thread.
pub trait PhotoEditor {
    /// The photo's colour adjustments, as the library holds them now.
    fn colours(&self) -> Colours;
    /// How many pixels have each intensity, 0 to 255, in the photo
    /// before its colour adjustments: what the levels are set on.
    fn histogram(&self) -> &[u64; 256];
    /// What ✦ Auto sets for the photo: its levels, from its histogram,
    /// and its shadows opened if it is dark.
    fn auto(&self) -> Colours;
    /// The photo without any edit, as Compare shows it.
    fn original(&self) -> gdk::Texture;
    /// The photo with `colours`, as large as the editor was opened for.
    /// Only the newest preview asked for is rendered: an older one still
    /// waiting completes with `None`.
    fn preview(&self, colours: Colours) -> LocalFuture<Option<gdk::Texture>>;
    /// The photo's straightening and crop, as the library holds them now.
    fn crop(&self) -> Crop;
    /// The photo straightened by `degrees`, as the crop mode frames it.
    fn crop_frame(&self, degrees: f64) -> CropFrame;
    /// The photo straightened by `degrees`, uncropped, with its colours:
    /// what the crop mode shows. Only the newest picture asked for is
    /// rendered, as with [`PhotoEditor::preview`].
    fn straightened(&self, degrees: f64) -> LocalFuture<Option<gdk::Texture>>;
    /// What the crop mode's Auto proposes, from the photo's pixels: for a
    /// scanned print, the angle that levels its picture and the crop to
    /// it, without the bed or the paper's border; for another photo, an
    /// angle alone (`rect` is `None`) when its edges agree on one. `None`
    /// when there is nothing to propose.
    fn auto_crop(&self) -> LocalFuture<Option<Crop>>;
    /// The photo's red-eye fixes, as the library holds them now.
    fn red_eyes(&self) -> Vec<StoredEye>;
    /// The fix of the disc `eye` of the photo shown, with its edits now.
    fn stored_eye(&self, eye: ShownEye) -> StoredEye;
    /// Where the fix `eye` shows on the photo, with its edits now.
    fn shown_eye(&self, eye: StoredEye) -> ShownEye;
    /// The photo with every edit, its red-eye fixes being `eyes`: what
    /// the red-eye mode shows. Only the newest picture asked for is
    /// rendered, as with [`PhotoEditor::preview`].
    fn with_red_eyes(&self, eyes: Vec<StoredEye>) -> LocalFuture<Option<gdk::Texture>>;
}

/// One photo or video on the timeline.
#[derive(Clone, Debug, PartialEq)]
pub struct TimelineItem {
    pub id: ItemId,
    /// The capture time, or the import time, read on the same clock, for
    /// an item without one.
    pub captured_at: LocalDateTime,
    /// Width over height as displayed, after the orientation flag.
    pub aspect_ratio: f32,
    pub kind: MediaKind,
    pub favourite: bool,
    /// Hidden: out of the timeline and the views made from it, still found
    /// by search, in its albums and tags, and in Hidden.
    pub hidden: bool,
    /// Whether the item has a capture time.
    pub dated: bool,
    /// Whether the item has a position: where it was taken.
    pub located: bool,
    /// The import that brought it in.
    pub import: ImportBatch,
    /// In the Trash: a file a replacement took the place of. Restoring it
    /// puts it back as its item's file ([`LibraryChange::PutBack`]).
    pub replaced: bool,
}

/// The items taken near one picture: what "Show pictures nearby" shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NearbyItems {
    /// The place the picture was taken in, by its own name alone
    /// ("Paris"), once the library has named it.
    pub place: Option<String>,
    /// The items out of the Trash taken within the distance asked, the
    /// picture among them, in no particular order.
    pub items: Vec<ItemId>,
}

/// Where an item was taken: what the map of photos shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Located {
    pub id: ItemId,
    pub position: Position,
}

/// What the grid shows over an item's thumbnail when the user asks for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemLabels {
    pub id: ItemId,
    /// The place it was taken in, by its own name alone ("Paris"), once
    /// the library has named it.
    pub place: Option<String>,
    /// The names of its tags, by name.
    pub tags: Vec<String>,
}

/// Which labels the grid shows over its thumbnails: none unless the user
/// turns them on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GridLabels {
    pub tags: bool,
    pub places: bool,
}

impl GridLabels {
    /// Whether any label shows.
    pub fn any(self) -> bool {
        self.tags || self.places
    }
}

/// How much of the world the map of a picture's place shows: all of it
/// unless the user asks for a closer view.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlaceMap {
    #[default]
    World,
    /// The place in the middle of a map 3,000 km across: what lies within
    /// 1,500 km to its west and to its east, and half as far to its north
    /// and to its south.
    Across3000,
    Across2000,
    Across1000,
}

impl PlaceMap {
    /// Every choice, the widest first.
    pub const ALL: [Self; 4] = [
        Self::World,
        Self::Across3000,
        Self::Across2000,
        Self::Across1000,
    ];

    /// How many kilometres across the map shows; `None` for the whole
    /// world.
    pub fn width_km(self) -> Option<u32> {
        match self {
            Self::World => None,
            Self::Across3000 => Some(3000),
            Self::Across2000 => Some(2000),
            Self::Across1000 => Some(1000),
        }
    }

    /// The choice that shows `width_km` across, the whole world for none.
    pub fn with_width_km(width_km: Option<u32>) -> Option<Self> {
        Self::ALL.into_iter().find(|map| map.width_km() == width_km)
    }
}

/// Why an item has no thumbnail.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoThumbnail {
    /// Its original is not where the library expects it, at this path:
    /// moved or deleted outside Glister. The item stays in the library.
    Missing(PathBuf),
    /// None can be made: the original cannot be read or decoded, or the
    /// item is gone.
    Unavailable,
}

/// What a capture-mode badge says about how the item was taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadgeKind {
    /// Which camera or lens: "Main camera", "Ultra-wide".
    Camera,
    /// A capture mode: "Night Sight", "Portrait", "Motion".
    Mode,
    /// A property of the file: "Ultra HDR".
    Feature,
}

/// A capture-mode badge. A source reports one only when the file proves
/// it.
#[derive(Clone, Debug, PartialEq)]
pub struct CaptureBadge {
    pub label: String,
    pub kind: BadgeKind,
}

/// The facts the hover card shows about one item. Each optional field is
/// `None` when the file does not record it.
#[derive(Clone, Debug, PartialEq)]
pub struct ItemDetails {
    pub captured_at: LocalDateTime,
    pub badges: Vec<CaptureBadge>,
    pub camera: Option<String>,
    pub f_number: Option<f32>,
    /// Exposure time in seconds.
    pub exposure_time: Option<f64>,
    pub iso: Option<u32>,
    /// Focal length in millimetres, as its 35 mm film equivalent.
    pub focal_length_35mm: Option<u32>,
    /// Where it was taken.
    pub position: Option<Position>,
    /// The place nearest to where it was taken, "Place, Region,
    /// Country", once the library has named it.
    pub place_name: Option<String>,
    /// The names of its tags, by name.
    pub tags: Vec<String>,
    /// Width and height in pixels, as displayed, when known.
    pub pixel_size: Option<(u32, u32)>,
    /// File size in bytes.
    pub file_size: u64,
    /// The file format's short name, such as "JPEG".
    pub format: String,
}

/// A Shotwell library found on this computer, as an import would read it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShotwellLibrary {
    pub photos: u32,
    pub videos: u32,
    pub events: u32,
    pub tags: u32,
    /// The folder whose pictures Glister adopts: the library's, or else
    /// the deepest one holding all of Shotwell's. `None` when Shotwell has
    /// no pictures.
    pub folder: Option<String>,
}

/// Whether there is a Shotwell library to import.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShotwellSearch {
    Found(ShotwellLibrary),
    /// None where Shotwell keeps it: `looked_at`.
    NotFound {
        looked_at: String,
    },
}

/// A step of a Shotwell import, as it starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportStep {
    /// Taking the state of Shotwell's database before reading it.
    Checking,
    /// Reading Shotwell's library into Glister's.
    Importing,
    /// Checking that Shotwell's database is as it was.
    Verifying,
}

/// What a Shotwell import did.
#[derive(Clone, Debug, PartialEq)]
pub struct ImportReport {
    pub added: u32,
    /// Items the library held already: left as they are.
    pub already_there: u32,
    /// Items whose file lies outside the library's folder: not imported.
    pub outside: u32,
    /// Items imported whose file is not on disk: they stay in the
    /// library, shown missing.
    pub missing: u32,
    pub events: u32,
    pub tags: u32,
    pub elapsed: Duration,
    /// Whether Shotwell's database is as before the import: the same
    /// size, modification time and SHA-256.
    pub shotwell_unchanged: bool,
}

/// What an import reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImportFrom {
    /// A folder the user chose: read whole, and only read.
    Folder(PathBuf),
    /// Files and folders dropped on the window or pasted: only read, each
    /// folder whole.
    Files(Vec<PathBuf>),
    /// A device, a phone, a camera, a memory card or a USB drive, named
    /// `name`, its files at `uri`. Only its DCIM folders are read if it
    /// has any, and the files imported may be deleted from it. Its files
    /// older than how far it was imported are left unread, unless `all`.
    Device {
        name: String,
        uri: String,
        all: bool,
    },
}

/// How far reading a folder to import is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FolderScanStep {
    /// Listing the folder: `found` photos and videos so far.
    Listing { found: u32 },
    /// Comparing the files whose size the library or the folder holds
    /// twice: `done` of `total`.
    Comparing { done: u32, total: u32 },
}

/// A new file a folder holds, shown before it is imported.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScannedFile {
    pub kind: MediaKind,
    /// When it was last modified, on this computer's clock, if the folder
    /// says: the closest to when it was taken that is known before it is
    /// read.
    pub modified: Option<LocalDateTime>,
    /// What it and its XMP sidecar take.
    pub bytes: u64,
}

/// What a folder holds, as an import would copy it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FolderScan {
    /// The photos and videos to copy, oldest first: what
    /// [`LibrarySource::scanned_thumbnail`] and
    /// [`LibrarySource::import_folder`] number them by.
    pub files: Vec<ScannedFile>,
    /// Files whose content the library holds, in the Trash or not.
    pub in_library: u32,
    /// The library's items that hold those files, each once.
    pub held: Vec<ItemId>,
    /// Files identical to another one in the folder, copied once.
    pub repeated: u32,
    /// Files that are not photos or videos Glister imports.
    pub unsupported: u32,
    /// Files and folders that could not be read.
    pub unreadable: u32,
    /// A device's files older than how far it was imported: not compared.
    pub imported_before: u32,
}

impl FolderScan {
    /// What the new files and their sidecars take, in bytes.
    pub fn bytes(&self) -> u64 {
        self.files.iter().map(|file| file.bytes).sum()
    }
}

/// How far a folder import is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FolderProgress {
    pub files_done: u32,
    pub files_total: u32,
    pub bytes_done: u64,
    pub bytes_total: u64,
}

/// What a folder import did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FolderReport {
    pub imported: u32,
    /// The items it stored, one for each file imported.
    pub items: Vec<ItemId>,
    /// Files skipped because the library holds them.
    pub in_library: u32,
    /// Files skipped because the folder holds them more than once: one
    /// of them is imported, or held by the library already.
    pub repeated: u32,
    /// The files not imported, by reason, such as "could not be read", and
    /// the first error the system gave for it, if any.
    pub failed: Vec<FolderFailure>,
    /// Files that are not photos or videos Glister imports.
    pub unsupported: u32,
    /// Whether the user stopped it before its last file.
    pub cancelled: bool,
    /// The library failed, which stopped the import.
    pub stopped: Option<String>,
    pub elapsed: Duration,
    /// The files deleted from the device once imported.
    pub deleted: u32,
    /// The files imported that could not be deleted from the device.
    pub not_deleted: Option<FolderFailure>,
    /// A device's files older than how far it was imported: not compared.
    pub imported_before: u32,
}

/// Files a folder import could not import, for one reason.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderFailure {
    pub count: u32,
    /// What happened to them: "could not be read".
    pub reason: String,
    /// The system's error for the first of them, if any.
    pub error: Option<String>,
}

/// What looking for new files in the library folder did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FoundFiles {
    /// Photos and videos added where they are.
    pub added: u32,
    /// Files holding what an item holds: copies, not added.
    pub in_library: u32,
    /// Files that could not be read.
    pub unreadable: u32,
    /// Whether the user stopped it before its last file.
    pub cancelled: bool,
}

/// How far keeping the library organised is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OrganiseProgress {
    /// Files looked at, of `total` not in their day folder.
    pub done: u32,
    pub total: u32,
    pub moved: u32,
}

/// What a run of keeping the library organised did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OrganiseReport {
    /// Files moved into their day folder.
    pub moved: u32,
    /// Items whose file is missing: left as they are.
    pub missing: u32,
    /// The files left where they are, by reason, and the first error the
    /// system gave for it.
    pub failed: Vec<FolderFailure>,
    /// Whether it stopped before its last file.
    pub stopped: bool,
}

/// What exported copies keep of the originals' metadata.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ExportMetadata {
    /// The capture date and time, the camera and exposure, the title, the
    /// comment and the location.
    Everything,
    /// The same without the location: the default.
    #[default]
    WithoutLocation,
    /// None at all.
    Nothing,
}

/// How to export copies.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportSettings {
    /// The photos' copies' long edge at most, in pixels; `None` keeps the
    /// original's size. Never larger than the original.
    pub long_edge: Option<u32>,
    /// The videos' copies' height at most, as videos are named (1080 for
    /// 1080p: the short side), in pixels; `None` keeps the original's
    /// size. Never larger than the original.
    pub video_height: Option<u32>,
    /// JPEG quality, 1 to 100.
    pub quality: u8,
    pub metadata: ExportMetadata,
    /// Where the copies go.
    pub folder: PathBuf,
}

/// How far an export is: `done` of `total` items, and `part` of the next
/// one, from 0 to 1, which a video says as it goes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ExportProgress {
    pub done: u32,
    pub total: u32,
    pub part: f64,
}

/// What "Export…" needs of an item to say how large it is and its copy
/// may be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExportSize {
    pub video: bool,
    /// Its file's size, in bytes.
    pub bytes: u64,
    /// Its picture's size as stored, in pixels; 0 when unknown.
    pub width: u32,
    pub height: u32,
}

/// Items an export could not copy, for one reason.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportFailure {
    pub count: u32,
    /// What happened to them: "could not be read".
    pub reason: String,
    /// The error for the first of them.
    pub error: String,
}

/// What an export did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExportReport {
    /// The photos exported.
    pub photos: u32,
    /// The videos exported.
    pub videos: u32,
    /// The copies written, in the order of their originals.
    pub copies: Vec<PathBuf>,
    /// Videos among them copied as they are though a smaller size was
    /// chosen and they are larger: they could not be made smaller safely.
    pub not_reduced: u32,
    /// The items not exported, by reason.
    pub failed: Vec<ExportFailure>,
    /// Whether the user stopped it before its last item.
    pub cancelled: bool,
    /// Why it stopped before its last item: a full disk.
    pub stopped: Option<String>,
    pub elapsed: Duration,
}

/// The settings the library defines, shown and set as they are: how much
/// of the machine background work may use, and how heavy pictures and
/// heavy videos are shrunk, with the values each offers.
pub use glister_domain::{
    BackgroundUsage, LONG_EDGE_STEP, MAX_LONG_EDGE, MAX_PHOTO_QUALITY, MAX_VIDEO_QUALITY,
    MIN_LONG_EDGE, MIN_PHOTO_QUALITY, PhotoEncoding, PhotoRescaling, VIDEO_SHORT_SIDES, VideoCodec,
    VideoRescaling,
};

/// Heavy pictures or Heavy videos.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HeavyKind {
    Pictures,
    Videos,
}

/// A photo or a video worth shrinking under the settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeavyItem {
    pub id: ItemId,
    /// Its file's size, in bytes.
    pub size: u64,
    /// A rough guess of the bytes shrinking it would save.
    pub saving: u64,
}

/// How far shrinking is: `done` of `total` items, and the one under way
/// `within` thousandths through.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ShrinkProgress {
    pub done: u32,
    pub total: u32,
    pub within: u16,
}

impl ShrinkProgress {
    /// The share done, from 0 to 1.
    pub fn fraction(self) -> f64 {
        let done = f64::from(self.done) + f64::from(self.within.min(1000)) / 1000.0;
        (done / f64::from(self.total.max(1))).min(1.0)
    }
}

/// What shrinking did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShrinkReport {
    /// Each item shrunk, with its original's file, now in the Trash.
    pub replaced: Vec<(ItemId, ItemId)>,
    /// The bytes saved.
    pub saved: u64,
    /// Items kept: their smaller copy saved too little.
    pub too_small: u32,
    /// Items kept for another reason, each with it.
    pub kept: Vec<(ItemId, String)>,
    /// Whether the user stopped it before its last item.
    pub cancelled: bool,
}

/// The library as the user interface sees it.
pub trait LibrarySource {
    /// Every item on the timeline, newest first. The first call completes
    /// once the library is read; each later one once the timeline has
    /// changed since the previous call's items (newly read file facts can
    /// move or reshape items), and never if it does not change.
    fn timeline(&self) -> LocalFuture<Result<Vec<TimelineItem>, String>>;

    /// The hover card's facts about `id`, or `None` if it is gone.
    fn details(&self, id: ItemId) -> LocalFuture<Option<ItemDetails>>;

    /// The place and the tags of `ids`, the items of a screenful of the
    /// grid, read at once: never one item at a time. An item with neither
    /// is left out.
    fn labels(&self, ids: Vec<ItemId>) -> LocalFuture<Result<Vec<ItemLabels>, String>>;

    /// A thumbnail of `id` whose longer edge is about `edge` device
    /// pixels, or why none can be made. Dropping the future cancels the
    /// request: an implementation should skip the work for a request
    /// nobody waits on any more, because fast scrolling abandons most of
    /// them.
    fn thumbnail(&self, id: ItemId, edge: u32) -> LocalFuture<Result<gdk::Texture, NoThumbnail>>;

    /// The photo `id` at full resolution, decoded from the original, or
    /// for a video its poster frame at the video's own size; `None` if it
    /// cannot be. Dropping the future cancels the decode.
    fn picture(&self, id: ItemId) -> LocalFuture<Option<gdk::Texture>>;

    /// The file of the video `id`, for the viewer to play; `None` for a
    /// photo or an item that is gone.
    fn video(&self, id: ItemId) -> LocalFuture<Option<PathBuf>>;

    /// Gives `frame` the video `id` from end to end, for the strip it is
    /// trimmed on: `count` equal stretches of it, each with its number
    /// (from 0) and a small frame from its middle, in the video's order,
    /// as they are decoded. A stretch that would repeat the frame before
    /// it is left out. Dropping the future stops the decoding.
    fn video_strip(
        &self,
        id: ItemId,
        count: u32,
        frame: Box<dyn Fn(u32, gdk::Texture)>,
    ) -> LocalFuture<()>;

    /// Where the clip of the Motion Photo `id` lies in its file, for the
    /// viewer to play in place; `None` for another item, or one whose file
    /// is missing or whose clip is not where its metadata says.
    fn motion_video(&self, id: ItemId) -> LocalFuture<Option<EmbeddedVideo>>;

    /// Where the library expects the originals of `ids`, in their order,
    /// for those whose file it knows; a file may be missing. Answered from
    /// what the source holds in memory, without touching the disk, so that
    /// a drag can ask as it starts: the one method that returns no future.
    fn originals(&self, ids: &[ItemId]) -> Vec<PathBuf>;

    /// Those of `ids` shown otherwise than their file says: edited in
    /// Shotwell, or rotated in Glister. Shared, they leave as copies made
    /// as Export makes them, so that what leaves is what is shown.
    /// Answered from memory, as [`Self::originals`] is.
    fn edited(&self, ids: &[ItemId]) -> HashSet<ItemId>;

    /// Whether the library holds no item, not even in the Trash: a new
    /// one, which opens on the Shotwell import.
    fn is_empty(&self) -> LocalFuture<Result<bool, String>>;

    /// Whether the viewer fills the space around a picture with the
    /// picture blurred, rather than a plain backdrop.
    fn viewer_blurred_fill(&self) -> LocalFuture<Result<bool, String>>;

    fn set_viewer_blurred_fill(&self, on: bool) -> LocalFuture<Result<(), String>>;

    /// Whether exported copies list their pictures' tags as keywords.
    fn export_tags(&self) -> LocalFuture<Result<bool, String>>;

    fn set_export_tags(&self, on: bool) -> LocalFuture<Result<(), String>>;

    /// Whether exported copies, and those sent by e-mail or opened in
    /// another application, leave without their location.
    fn remove_location(&self) -> LocalFuture<Result<bool, String>>;

    fn set_remove_location(&self, on: bool) -> LocalFuture<Result<(), String>>;

    /// Whether tag suggestions are on: the photos are then described in
    /// the background, so that a tag finds the photos that look like its
    /// own.
    fn tag_suggestions_enabled(&self) -> LocalFuture<Result<bool, String>>;

    fn set_tag_suggestions_enabled(&self, on: bool) -> LocalFuture<Result<(), String>>;

    /// Whether exported copies carry no metadata at all.
    fn remove_all_metadata(&self) -> LocalFuture<Result<bool, String>>;

    fn set_remove_all_metadata(&self, on: bool) -> LocalFuture<Result<(), String>>;

    /// Whether a video in the timeline plays in its thumbnail, muted,
    /// while the pointer rests on it.
    fn play_videos_on_hover(&self) -> LocalFuture<Result<bool, String>>;

    fn set_play_videos_on_hover(&self, on: bool) -> LocalFuture<Result<(), String>>;

    fn background_usage(&self) -> LocalFuture<Result<BackgroundUsage, String>>;

    fn set_background_usage(&self, usage: BackgroundUsage) -> LocalFuture<Result<(), String>>;

    /// The threads `usage` gives background work on this machine, and the
    /// machine's logical processors.
    fn background_threads(&self, usage: BackgroundUsage) -> (usize, usize);

    /// Whether a person's page opens on their faces rather than their
    /// photos, as last chosen.
    fn person_page_faces(&self) -> LocalFuture<Result<bool, String>>;

    fn set_person_page_faces(&self, on: bool) -> LocalFuture<Result<(), String>>;

    /// Which labels the grid shows over its thumbnails, as last chosen.
    fn grid_labels(&self) -> LocalFuture<Result<GridLabels, String>>;

    fn set_grid_labels(&self, labels: GridLabels) -> LocalFuture<Result<(), String>>;

    /// How much of the world the map of a picture's place shows.
    fn place_map(&self) -> LocalFuture<Result<PlaceMap, String>>;

    fn set_place_map(&self, map: PlaceMap) -> LocalFuture<Result<(), String>>;

    /// Whether there is a Shotwell library on this computer, and what it
    /// holds.
    fn shotwell(&self) -> LocalFuture<Result<ShotwellSearch, String>>;

    /// Changes the capture date and time of `ids` as `change` says.
    /// Completes with what changed; the timeline changes at once.
    fn change_dates(
        &self,
        ids: Vec<ItemId>,
        change: DateChange,
    ) -> LocalFuture<Result<DatesChanged, String>>;

    /// Puts back `dates` exactly, as [`LibrarySource::change_dates`]
    /// reported them, for the items that still exist: what undoes or
    /// redoes a change of dates. Completes with each item put back and
    /// its time on the timeline, which changes at once.
    fn restore_dates(
        &self,
        dates: Vec<StoredDate>,
    ) -> LocalFuture<Result<Vec<(ItemId, LocalDateTime)>, String>>;

    /// Where the items `ids` were taken: those without a position, and
    /// the places of the others.
    fn selection_places(&self, ids: Vec<ItemId>) -> LocalFuture<Result<SelectionPlaces, String>>;

    /// What the map draws, once it is read: at once from then on.
    fn atlas(&self) -> LocalFuture<Atlas>;

    /// The towns whose name starts with `text`, from the offline place
    /// index: those the library's items are already named after first,
    /// then by name. An error when the index is not installed.
    fn find_places(&self, text: String) -> LocalFuture<Result<Vec<PlaceChoice>, String>>;

    /// Gives the items `ids` the position `position`, as set by hand: the
    /// library keeps it, their sidecars state it, and their files stay as
    /// they are. Completes with what changed, the items named after the
    /// place nearest to it.
    fn set_place(
        &self,
        ids: Vec<ItemId>,
        position: Position,
    ) -> LocalFuture<Result<PlacesChanged, String>>;

    /// Puts back `places` exactly, as [`LibrarySource::set_place`]
    /// reported them, for the items that still exist: what undoes or
    /// redoes a change of place. Completes with each item put back.
    fn restore_places(&self, places: Vec<StoredPlace>) -> LocalFuture<Result<Vec<ItemId>, String>>;

    /// Turns the photos among `ids` a quarter turn. Only how the library
    /// shows them changes: their files stay as they are. Videos are left
    /// alone: they play as their files say. Completes with the photos
    /// turned: their pictures and thumbnails are made turned from then
    /// on, and the timeline changes at once, with their new shapes.
    fn rotate(&self, ids: Vec<ItemId>, turn: Turn) -> LocalFuture<Result<Rotated, String>>;

    /// Makes `edit` to the videos among `ids`, one at a time in the
    /// background: each is copied with the edit made, nothing re-encoded,
    /// and the copy replaces it once it is proven to differ only as asked;
    /// the originals go to the Trash. Completes with what was edited and
    /// what was kept, and why.
    fn edit_videos(
        &self,
        ids: Vec<ItemId>,
        edit: VideoEdit,
    ) -> LocalFuture<Result<ShrinkReport, String>>;

    /// Puts back `orientations` exactly, as [`LibrarySource::rotate`]
    /// reported them, for the photos that still exist: what undoes or
    /// redoes a rotation. Completes with each photo whose picture turned,
    /// as [`LibrarySource::rotate`] does.
    fn restore_orientations(
        &self,
        orientations: Vec<StoredOrientation>,
    ) -> LocalFuture<Result<Vec<ItemId>, String>>;

    /// Opens the photo `id` in the Edit card, its pictures no longer
    /// than `long_edge`: its file is decoded once, off the GTK thread.
    fn edit(&self, id: ItemId, long_edge: u32) -> LocalFuture<Result<Rc<dyn PhotoEditor>, String>>;

    /// Gives the photo `id` the colour adjustments `colours`; its other
    /// edits stay. Only how the library shows it changes: its file stays
    /// as it is. Completes once stored: its pictures and thumbnails are
    /// made with them from then on, and the timeline changes at once.
    fn set_colours(
        &self,
        id: ItemId,
        colours: Colours,
    ) -> LocalFuture<Result<EditsChanged, String>>;

    /// Gives the photo `id` the straightening and crop `crop`, as
    /// [`LibrarySource::set_colours`] stores colours.
    fn set_crop(&self, id: ItemId, crop: Crop) -> LocalFuture<Result<EditsChanged, String>>;

    /// Gives the photo `id` the red-eye fixes `eyes`, in place of its
    /// own, as [`LibrarySource::set_colours`] stores colours.
    fn set_red_eyes(
        &self,
        id: ItemId,
        eyes: Vec<StoredEye>,
    ) -> LocalFuture<Result<EditsChanged, String>>;

    /// Clears every edit of the photo `id`, Shotwell's included, as
    /// [`LibrarySource::set_colours`] stores an edit.
    fn revert_edits(&self, id: ItemId) -> LocalFuture<Result<EditsChanged, String>>;

    /// Puts back `edits` exactly, as an edit reported them, for the
    /// photos that still exist: what undoes or redoes an edit. Completes
    /// with each photo put back, as [`LibrarySource::set_colours`] does.
    fn restore_edits(&self, edits: Vec<StoredEdits>) -> LocalFuture<Result<Vec<ItemId>, String>>;

    /// Imports the Shotwell library [`LibrarySource::shotwell`] found,
    /// reading it only; `step` is told each step as it starts. The
    /// timeline changes once it is done.
    fn import_shotwell(
        &self,
        step: Box<dyn Fn(ImportStep)>,
    ) -> LocalFuture<Result<ImportReport, String>>;

    /// The folder new imports are copied into, in Year/Month/Day folders;
    /// `None` until the library has one.
    fn library_folder(&self) -> LocalFuture<Result<Option<PathBuf>, String>>;

    /// Gives a library without one `folder` to copy its imports into. A
    /// library with one is told its folder moved to `folder`, whose files
    /// it then reads: no file is moved. Refused unless `folder` holds the
    /// library's files, and, for a library kept organised, unless its
    /// disk can move files safely.
    fn set_library_folder(&self, folder: PathBuf) -> LocalFuture<Result<(), String>>;

    /// Looks for photos and videos in the library folder that the library
    /// does not hold, and adds them where they are; `step` is told how far
    /// the search is. Completes with `None` if `cancel` is set during the
    /// search; set later, it stops adding. The timeline changes once done.
    fn add_found_files(
        &self,
        step: Box<dyn Fn(FolderScanStep)>,
        cancel: Arc<AtomicBool>,
    ) -> LocalFuture<Result<Option<FoundFiles>, String>>;

    /// Whether the library keeps its files organised in Year/Month/Day
    /// folders, rather than leaving them where they are: the default.
    fn keep_organised(&self) -> LocalFuture<Result<bool, String>>;

    /// Keeps the library organised, or leaves its files alone. Turning it
    /// on is refused for a library without a folder, or whose folder's
    /// disk cannot move files safely. It moves nothing itself: see
    /// [`LibrarySource::organise`].
    fn set_keep_organised(&self, on: bool) -> LocalFuture<Result<(), String>>;

    /// Finishes the moves an interrupted run left, then, if the library is
    /// kept organised, moves each file not in its Year/Month/Day folder
    /// there, with its sidecar; `progress` is told how far it is. It waits
    /// while `pause` is set, and stops soon after `stop` is. A library
    /// whose files are left alone, with nothing to finish, completes at
    /// once without touching a file. The timeline follows the moves.
    fn organise(
        &self,
        progress: Box<dyn Fn(OrganiseProgress)>,
        pause: Arc<AtomicBool>,
        stop: Arc<AtomicBool>,
    ) -> LocalFuture<Result<OrganiseReport, String>>;

    /// Reads `from`, a folder or a device, and compares its files with the
    /// library's; `step` is told how far it is. Completes with `None` once
    /// `cancel` is set.
    fn scan_folder(
        &self,
        from: ImportFrom,
        step: Box<dyn Fn(FolderScanStep)>,
        cancel: Arc<AtomicBool>,
    ) -> LocalFuture<Result<Option<FolderScan>, String>>;

    /// The thumbnail of the new file numbered `index` the last
    /// [`LibrarySource::scan_folder`] found, about `edge` pixels on its
    /// long side, read from the folder or the device; or why there is none.
    fn scanned_thumbnail(
        &self,
        index: u32,
        edge: u32,
    ) -> LocalFuture<Result<gdk::Texture, NoThumbnail>>;

    /// Copies the `chosen` new files the last
    /// [`LibrarySource::scan_folder`] found, by their numbers, into the
    /// library folder, as one import; `progress` is told how far it is,
    /// and `in_library` the number of each file once the library holds
    /// it, copied or held already. Once `cancel` is set, it stops after
    /// the current file and keeps what it copied. The timeline changes
    /// once it is done.
    /// `delete_from_device` deletes each file from the device it was read
    /// on once its copy is verified and stored: refused for a folder.
    fn import_folder(
        &self,
        chosen: Vec<u32>,
        delete_from_device: bool,
        progress: Box<dyn Fn(FolderProgress)>,
        in_library: Box<dyn Fn(u32)>,
        cancel: Arc<AtomicBool>,
    ) -> LocalFuture<Result<FolderReport, String>>;

    /// The size of each of `items` the library holds, in no particular
    /// order, read in one query.
    fn export_sizes(&self, items: Vec<ItemId>) -> LocalFuture<Result<Vec<ExportSize>, String>>;

    /// Exports copies of `items`, photos and videos, in their order, as
    /// `settings` says. `progress` is told how far it is. Once `cancel`
    /// is set, it stops after the current photo, or within the current
    /// video, and keeps the copies made. The originals, their sidecars
    /// and the library stay as they are.
    fn export(
        &self,
        items: Vec<ItemId>,
        settings: ExportSettings,
        progress: Box<dyn Fn(ExportProgress)>,
        cancel: Arc<AtomicBool>,
    ) -> LocalFuture<Result<ExportReport, String>>;

    /// How heavy pictures are shrunk.
    fn photo_rescaling(&self) -> LocalFuture<Result<PhotoRescaling, String>>;

    /// Stores how heavy pictures are shrunk.
    fn set_photo_rescaling(&self, rescaling: PhotoRescaling) -> LocalFuture<Result<(), String>>;

    /// The photos out of the Trash worth shrinking under the settings,
    /// largest file first.
    fn heavy_pictures(&self) -> LocalFuture<Result<Vec<HeavyItem>, String>>;

    /// Shrinks the photos among `items` still worth it, one at a time in
    /// the background, each replaced by its smaller copy only once that
    /// passed every quality gate; the originals go to the Trash.
    /// `progress` is told how far it is. Once `cancel` is set, it stops
    /// during the current picture, which stays as it is.
    fn shrink(
        &self,
        items: Vec<ItemId>,
        progress: Box<dyn Fn(ShrinkProgress)>,
        cancel: Arc<AtomicBool>,
    ) -> LocalFuture<Result<ShrinkReport, String>>;

    /// How heavy videos are re-encoded.
    fn video_rescaling(&self) -> LocalFuture<Result<VideoRescaling, String>>;

    /// Stores how heavy videos are re-encoded.
    fn set_video_rescaling(&self, rescaling: VideoRescaling) -> LocalFuture<Result<(), String>>;

    /// The videos out of the Trash worth re-encoding under the settings,
    /// largest file first.
    fn heavy_videos(&self) -> LocalFuture<Result<Vec<HeavyItem>, String>>;

    /// Re-encodes the videos among `items` still worth it, one at a time
    /// in the background at idle priority, their sound copied as it is;
    /// each is replaced by its copy only once that passed every gate, and
    /// the originals go to the Trash. `progress` is told how far it is,
    /// within each video too. Once `cancel` is set, it stops during the
    /// current video, which stays as it is.
    fn shrink_videos(
        &self,
        items: Vec<ItemId>,
        progress: Box<dyn Fn(ShrinkProgress)>,
        cancel: Arc<AtomicBool>,
    ) -> LocalFuture<Result<ShrinkReport, String>>;

    /// Every event with an item the timeline shows, the newest first by
    /// its earliest such item.
    fn events(&self) -> LocalFuture<Result<Vec<Event>, String>>;

    /// The items of `event` the timeline shows (out of the Trash, not
    /// hidden); none for an event that is gone.
    fn event_items(&self, event: EventId) -> LocalFuture<Result<Vec<ItemId>, String>>;

    /// Merges `events`, two or more, into the earliest of them: it takes
    /// every item of the others, keeps its cover, and takes the name of
    /// the earliest event named if it has none.
    fn merge_events(&self, events: Vec<EventId>) -> LocalFuture<Result<EventsChanged, String>>;

    /// Moves `items` into a new event, unnamed; the rest of their events
    /// stays.
    fn move_to_new_event(&self, items: Vec<ItemId>) -> LocalFuture<Result<EventsChanged, String>>;

    /// Every album, by name.
    fn albums(&self) -> LocalFuture<Result<Vec<Album>, String>>;

    /// The items of `album`, out of the Trash: for a smart album, what its
    /// query finds now, as [`Self::search`]; none for an album that is
    /// gone.
    fn album_items(&self, album: AlbumId) -> LocalFuture<Result<Vec<ItemId>, String>>;

    /// A new album named `name`, holding `items`.
    fn create_album(
        &self,
        name: String,
        items: Vec<ItemId>,
    ) -> LocalFuture<Result<AlbumId, String>>;

    /// A new smart album named `name`, saving the search `query`.
    fn create_smart_album(
        &self,
        name: String,
        query: String,
    ) -> LocalFuture<Result<AlbumId, String>>;

    /// Every tag, as a tree: each after the tag it sits under, those beside
    /// each other by name.
    fn tags(&self) -> LocalFuture<Result<Vec<Tag>, String>>;

    /// The items of `tag`, out of the Trash, without its sub-tags'; none
    /// for a tag that is gone.
    fn tag_items(&self, tag: TagId) -> LocalFuture<Result<Vec<ItemId>, String>>;

    /// The photos without `tag` that look like its own, most alike first;
    /// none until enough of the library has been looked at.
    fn tag_suggestions(&self, tag: TagId) -> LocalFuture<Result<Vec<ItemId>, String>>;

    /// How many items, those in the Trash included, have `tag` or one of
    /// the tags under it: what deleting it takes the tags off.
    fn tagged_count(&self, tag: TagId) -> LocalFuture<Result<u32, String>>;

    /// A new tag at the top, named `name`, on `items`.
    fn create_tag(&self, name: String, items: Vec<ItemId>) -> LocalFuture<Result<TagId, String>>;

    /// Deletes `tag` and the tags under it, taking them off their items,
    /// which stay. Completes with what brings them back
    /// ([`LibraryChange::RestoreTags`]).
    fn delete_tag(&self, tag: TagId) -> LocalFuture<Result<Vec<DeletedTag>, String>>;

    /// Moves `tags` under `parent`, or to the top with `None`; with
    /// `folder`, under a new tag of that name made under `parent`, on no
    /// item. A tag they left that holds nothing any more (no tag under it,
    /// no item) goes away, as a folder left empty does. Completes with
    /// what undoes and redoes it ([`LibraryChange::PlaceTags`]).
    fn move_tags(
        &self,
        tags: Vec<TagId>,
        parent: Option<TagId>,
        folder: Option<String>,
    ) -> LocalFuture<Result<TagsMoved, String>>;

    /// Stores `change`. Completes once stored with the items it changed
    /// (none for a rename; for an album's or a tag's deletion, the items it
    /// held; for its restoration, those it holds again), or with an error to show. The
    /// timeline is not read again for it: the interface shows the change
    /// itself.
    fn change(&self, change: LibraryChange) -> LocalFuture<Result<Vec<ItemId>, String>>;

    /// Points `item`, whose original is missing, at `file`, which the user
    /// found inside the library folder; then every other item whose
    /// original is missing from the same folder at the same place under
    /// the folder `file` is in, where a file of the size the library
    /// records is. No file moves, and an item whose original is where the
    /// library expects it is never relinked. Completes with the items
    /// relinked, `item` first, or with an error to show; the timeline is
    /// then read again, as for [`LibraryChange::Relink`].
    fn relink(&self, item: ItemId, file: PathBuf) -> LocalFuture<Result<Relinked, String>>;

    /// Replaces the file of the photo `item` with a copy of `file`, the
    /// user's, which must be a picture Glister can read; `file` itself is
    /// never changed. The item keeps all that is its own: albums, tags,
    /// date, faces' names. Its file goes to the Trash, from which
    /// [`LibraryChange::PutBack`] puts it back. Completes with that file,
    /// in the Trash, or with an error to show; the timeline is then read
    /// again.
    fn replace_file(&self, item: ItemId, file: PathBuf) -> LocalFuture<Result<ItemId, String>>;

    /// The items whose original is missing now, the Trash's included, in
    /// no order: every file is looked for, away from the main loop. An
    /// error while the library folder is not there, rather than every
    /// item.
    fn missing_originals(&self) -> LocalFuture<Result<Vec<ItemId>, String>>;

    /// Removes from the library those of `items` whose original is
    /// missing, each looked for again; the others stay. No file is
    /// touched. Their tags, albums, faces and edits go with them, for
    /// good. Completes with the items removed.
    fn remove_from_library(&self, items: Vec<ItemId>) -> LocalFuture<Result<Vec<ItemId>, String>>;

    /// Looks, once, in the background, for the files changed outside
    /// Glister since the library read them: those whose size or
    /// modification time differs. Their facts, thumbnails, signatures for
    /// Duplicates and face scans are made again; each stays the same item,
    /// with its tags, albums, dates, marks and named faces. No file is
    /// written, and no item leaves the library; a missing file is not a
    /// changed one. Completes with the items whose files changed, the
    /// Trash's included, the timeline then read again; an error while the
    /// library folder is not there.
    fn changed_files(&self) -> LocalFuture<Result<Vec<ItemId>, String>>;

    /// Forgets the stored thumbnails of `items`: they are made again from
    /// their files when next asked for.
    fn rebuild_thumbnails(&self, items: Vec<ItemId>) -> LocalFuture<Result<(), String>>;

    /// The items in the Trash, newest first, as the timeline orders them.
    fn trash(&self) -> LocalFuture<Result<Vec<TimelineItem>, String>>;

    /// The bytes the files in the Trash take: what emptying it frees.
    fn trash_size(&self) -> LocalFuture<Result<u64, String>>;

    /// The items out of the Trash that match `query`, in no particular
    /// order. Each word must match, ignoring case and accents, the item's
    /// title, comment, camera, file name, kind or capture modes, the path
    /// of one of its tags, the name of one of its albums or of its event,
    /// or, for a date (2019, 2019-07, 2019-07-14), its capture date.
    fn search(&self, query: String) -> LocalFuture<Result<Vec<ItemId>, String>>;

    /// The items out of the Trash captured on the month and day of
    /// `today`, any wall-clock time of that day, in an earlier year, in no
    /// particular order. On 28 February of a year without a 29th, those
    /// of 29 February come too.
    fn on_this_day(&self, today: LocalDateTime) -> LocalFuture<Result<Vec<ItemId>, String>>;

    /// The items out of the Trash taken within `metres` of where `item`
    /// was taken, hidden ones included, with the place it was taken in;
    /// nothing if it has no position.
    fn nearby(&self, item: ItemId, metres: u32) -> LocalFuture<Result<NearbyItems, String>>;

    /// Every item out of the Trash that has a position, hidden ones
    /// included, with it, in no particular order: what the map of photos
    /// shows. One query, sized for the whole library.
    fn located(&self) -> LocalFuture<Result<Vec<Located>, String>>;

    /// Deletes for good those of `items` that are in the Trash: their
    /// files, then the library's records of them. Completes with the items
    /// deleted; the others stay in the Trash (their file could not be
    /// deleted, or is not one the library may delete).
    fn delete_for_good(&self, items: Vec<ItemId>) -> LocalFuture<Result<Vec<ItemId>, String>>;

    /// The groups of copies of one picture among the photos out of the
    /// Trash, hidden ones included, newest first: resized or recompressed
    /// copies, and files with the same bytes. Photos whose copies were not
    /// looked for yet take no part until they are, nor photos whose
    /// original is missing.
    fn duplicates(&self) -> LocalFuture<Result<Vec<DuplicateGroup>, String>>;

    /// Completes once more photos were looked at for copies since it was
    /// last asked: [`Self::duplicates`] may find more. The timeline does
    /// not change for it.
    fn duplicates_changed(&self) -> LocalFuture<()>;

    /// The user keeps `keep` among `group`, the copies shown with it: it is
    /// kept first from now on, and none of the others is.
    fn keep_duplicate(&self, group: Vec<ItemId>, keep: ItemId) -> LocalFuture<Result<(), String>>;

    /// The user says `group` are not copies of each other: no two of them
    /// are grouped again.
    fn dismiss_duplicates(&self, group: Vec<ItemId>) -> LocalFuture<Result<(), String>>;

    /// Moves to the Trash exactly the items each of `removals` names to
    /// remove, those out of it, after merging into its kept item their
    /// albums, tags and favourite mark; no file is touched. A group whose
    /// kept item is gone or in the Trash is left as it is. Fails, moving
    /// nothing, when an item is named both to keep and to remove.
    fn remove_duplicates(
        &self,
        removals: Vec<DuplicateRemoval>,
    ) -> LocalFuture<Result<RemovedDuplicates, String>>;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn civil(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> CivilDateTime {
        CivilDateTime {
            year,
            month,
            day,
            hour,
            minute,
            second: 0,
        }
    }

    #[test]
    fn the_epoch_and_known_dates_round_trip() {
        assert_eq!(LocalDateTime::from_civil(civil(1970, 1, 1, 0, 0)).0, 0);
        // 2026-11-28 14:15, a Saturday.
        let date = LocalDateTime::from_civil(civil(2026, 11, 28, 14, 15));
        assert_eq!(date.0, 1_795_875_300);
        assert_eq!(date.civil(), civil(2026, 11, 28, 14, 15));
        // Leap day, and a date before the epoch.
        for value in [civil(2024, 2, 29, 23, 59), civil(1969, 12, 31, 1, 2)] {
            assert_eq!(LocalDateTime::from_civil(value).civil(), value);
        }
    }

    #[test]
    fn every_day_of_a_quarter_century_round_trips() {
        let first = LocalDateTime::from_civil(civil(2002, 1, 1, 0, 0)).day_number();
        let last = LocalDateTime::from_civil(civil(2026, 12, 31, 0, 0)).day_number();
        let mut previous = civil(2001, 12, 31, 0, 0);
        for day in first..=last {
            let date = LocalDateTime(day * SECONDS_PER_DAY).civil();
            assert!(
                (date.year, date.month, date.day) > (previous.year, previous.month, previous.day)
            );
            assert_eq!(LocalDateTime::from_civil(date).day_number(), day);
            previous = date;
        }
        assert_eq!(
            (previous.year, previous.month, previous.day),
            (2026, 12, 31)
        );
    }
}
