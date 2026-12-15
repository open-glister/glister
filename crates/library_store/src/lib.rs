// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! SQLite library database: schema, migrations, queries.
//!
//! [`LibraryStore`] owns one connection. Reads take `&self`; writes that
//! span several statements take `&mut self` and run in one transaction.
//! Every query is sized for the full library (50,000+ items): none runs per
//! row.

#![forbid(unsafe_code)]

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use glister_places::Places;
use rusqlite::Connection;

mod albums;
mod capture_times;
mod changed;
mod codec;
mod content;
mod duplicates;
mod edits;
mod faces;
mod file_facts;
mod heavy;
mod heavy_videos;
mod import;
mod items;
mod located;
mod locations;
mod migrations;
mod missing;
mod moves;
mod nearby;
mod on_this_day;
mod organisation;
mod orientations;
mod people;
mod photo_edits;
mod places;
mod replace;
mod schema;
mod search;
mod sidecars;
mod tags;
mod themes;
mod trash;

pub use albums::AlbumSummary;
pub use capture_times::{CaptureTimeChange, CaptureTimeChanged, CaptureTimeState};
pub use content::{SameSizeItem, SourceFileHash};
pub use duplicates::{
    DuplicateGroup, DuplicateRemoval, MAX_ASPECT_DIFFERENCE, MAX_CAPTURE_GAP_SECONDS,
    PictureSignature, RemovedDuplicates, SIGNATURE_BYTES, Unmerged,
};
pub use edits::{EditCounts, EditedFacts};
pub use faces::{FaceStats, FaceToEmbed, UnscannedPhoto};
pub use file_facts::{FileFacts, UnreadFile};
pub use heavy::HeavyPicture;
pub use heavy_videos::HeavyVideo;
pub use import::{ImportCounts, ImportedEvent, ImportedItem, ImportedTag, LibraryImport};
pub use items::{MonthCount, TimelineEntry};
pub use locations::{LocationChanged, LocationState, Locations};
pub use missing::StoredFile;
pub use moves::{FileIdentity, FileMove, PlacedItem};
pub use organisation::{EVENT_GAP_SECONDS, EventPlacement, EventSummary, EventsChanged};
pub use orientations::{OrientationChanged, OrientationState};
pub use people::{FaceDetails, FaceInPhoto, GroupSummary, PersonSummary};
pub use photo_edits::{EditedPhoto, EditsChanged, EditsState};
pub use places::ItemLabels;
pub use replace::{NewFile, NewPicture, PlacedFile, ReplacedFile, Replacement};
pub use search::fold;
pub use sidecars::{KeywordsDue, KeywordsWritten, SidecarDue, SidecarKeywords, SidecarValues};
pub use tags::{DeletedTag, TagPlacement, TagSummary, TagsMoved};
pub use themes::THEME_VALUES;

pub type StoreResult<T> = Result<T, StoreError>;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum StoreError {
    Database(String),
    /// The database was written by a newer Glister.
    DatabaseAhead {
        current: u32,
        supported: u32,
    },
    /// The file holds tables but no schema version: not a Glister library.
    UnversionedDatabaseNotEmpty,
    MigrationFailed {
        version: u32,
        description: &'static str,
        detail: String,
    },
    /// The copy kept before a migration could not be made: the library
    /// was left as it was.
    BackupFailed(String),
    LibraryRootNotAbsolute(PathBuf),
    /// The library already has another root: its items' paths are
    /// relative to that one.
    LibraryRootDiffers {
        recorded: PathBuf,
    },
    /// A correction names a face that no longer exists.
    UnknownFace(u64),
    /// A merge names a person who no longer exists.
    UnknownPerson(u64),
    /// A change names an album that no longer exists.
    UnknownAlbum(glister_domain::AlbumId),
    /// A change names a tag that no longer exists.
    UnknownTag(glister_domain::TagId),
    /// A change names an event that no longer exists.
    UnknownEvent(glister_domain::EventId),
    /// Another tag beside it has that name.
    TagExists(String),
    /// A tag cannot go under itself, nor under a tag under it.
    TagUnderItself(glister_domain::TagId),
    /// A tag name must hold something.
    InvalidTagName(String),
    /// A correction arrived after People was turned off, and its data
    /// deleted: nothing was stored.
    PeopleOff,
    /// The face is no longer a face shown as the person the change was
    /// made for: a correction was stored meanwhile.
    FaceChanged(u64),
    /// A rescan or recompute changed what the user said about a face: a
    /// bug, refused before anything was written.
    MachinePassChangedUserFacts,
    /// A capture time's year outside 1 to 9999.
    YearOutOfRange(i32),
    /// A change names an item that no longer exists.
    UnknownItem(i64),
    /// A removal of duplicates names this item both to keep and to
    /// remove: a bug, refused before anything was moved.
    KeptAndRemoved(i64),
    /// A replacement of this item's file is not journaled as asked, or
    /// the item changed meanwhile: nothing was stored.
    ReplacementChanged(i64),
    /// This item's edits cannot be restated for the file made of its
    /// own: nothing was stored.
    EditsCannotFollow(i64),
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Database(detail) => write!(f, "library database error: {detail}"),
            Self::DatabaseAhead { current, supported } => write!(
                f,
                "the library database is at schema version {current}, newer than this \
                 build's {supported}"
            ),
            Self::UnversionedDatabaseNotEmpty => {
                f.write_str("the file holds tables but is not a Glister library")
            }
            Self::MigrationFailed {
                version,
                description,
                detail,
            } => write!(f, "migration {version} ({description}) failed: {detail}"),
            Self::BackupFailed(detail) => write!(
                f,
                "the library was not upgraded: a copy of it could not be kept first: {detail}"
            ),
            Self::LibraryRootNotAbsolute(root) => {
                write!(f, "the library root {} is not absolute", root.display())
            }
            Self::LibraryRootDiffers { recorded } => write!(
                f,
                "the library already has its root at {}",
                recorded.display()
            ),
            Self::UnknownFace(id) => write!(f, "face {id} no longer exists"),
            Self::UnknownPerson(id) => write!(f, "person {id} no longer exists"),
            Self::UnknownAlbum(id) => write!(f, "album {} no longer exists", id.get()),
            Self::UnknownTag(id) => write!(f, "tag {} no longer exists", id.get()),
            Self::UnknownEvent(id) => write!(f, "event {} no longer exists", id.get()),
            Self::TagExists(name) => write!(f, "a tag named “{name}” exists already there"),
            Self::TagUnderItself(_) => write!(f, "a tag cannot go under itself"),
            Self::InvalidTagName(name) => write!(
                f,
                "“{name}” cannot name a tag: a name needs a character other than a space"
            ),
            Self::PeopleOff => f.write_str("People is off"),
            Self::FaceChanged(id) => write!(f, "face {id} changed meanwhile"),
            Self::MachinePassChangedUserFacts => {
                f.write_str("a face scan tried to change a user correction; nothing was stored")
            }
            Self::YearOutOfRange(year) => write!(f, "the year {year} is not between 1 and 9999"),
            Self::UnknownItem(id) => write!(f, "item {id} no longer exists"),
            Self::EditsCannotFollow(id) => write!(
                f,
                "the edits of item {id} cannot follow its new file; it was not replaced"
            ),
            Self::ReplacementChanged(id) => write!(
                f,
                "the file of item {id} changed meanwhile; it was not replaced"
            ),
            Self::KeptAndRemoved(id) => write!(
                f,
                "item {id} was both kept and marked for removal; nothing was moved"
            ),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<rusqlite::Error> for StoreError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Database(error.to_string())
    }
}

#[derive(Debug)]
pub struct LibraryStore {
    connection: Connection,
    /// The place index that names the items' locations, if any
    /// ([`Self::set_places`]).
    places: Option<Arc<Places>>,
}

impl LibraryStore {
    /// Open the library database at `path`, creating it and its parent
    /// folder if needed, and bring it to the current schema. Connections
    /// may open an existing library at once, but only one may create it:
    /// SQLite answers the others' switch to WAL with "database is locked".
    pub fn open(path: impl AsRef<Path>) -> StoreResult<Self> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| StoreError::Database(error.to_string()))?;
        }
        Self::from_connection(Connection::open(path)?, Some(path))
    }

    /// A library that lives in memory, for tests.
    pub fn open_in_memory() -> StoreResult<Self> {
        Self::from_connection(Connection::open_in_memory()?, None)
    }

    /// The library over `connection`, of the database `file` unless it is
    /// in memory.
    fn from_connection(mut connection: Connection, file: Option<&Path>) -> StoreResult<Self> {
        // SQLite keeps `:memory:` databases out of WAL silently, so tests
        // need no special case. `foreign_keys` is per connection and must
        // be set outside a transaction. `secure_delete` zeroes deleted rows,
        // so no face embedding a rescan replaced lingers in the file.
        connection.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             PRAGMA secure_delete = ON;",
        )?;
        // `rarray(?)`: a set of ids bound as one parameter.
        rusqlite::vtab::array::load_module(&connection)?;
        search::register(&connection)?;
        // The face scanner writes through a connection of its own. A
        // transaction that reads before it writes would fail if the other
        // connection committed in between: take the write lock up front,
        // waiting for it (rusqlite's busy timeout, 5 s).
        connection.set_transaction_behavior(rusqlite::TransactionBehavior::Immediate);
        // One connection of this process at a time copies and upgrades
        // the library: the others then find it up to date, and make no
        // copy of their own.
        static UPGRADING: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let upgrading = UPGRADING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(file) = file {
            migrations::back_up_before_migrating(&connection, file)?;
        }
        migrations::apply_pending(&mut connection)?;
        drop(upgrading);
        Ok(Self {
            connection,
            places: None,
        })
    }

    /// How long a write waits for another connection's write lock before
    /// it fails: 5 s unless set. People's corrections wait out a whole
    /// face-scanner batch this way, on a thread of their own.
    pub fn set_busy_timeout(&self, timeout: std::time::Duration) -> StoreResult<()> {
        self.connection.busy_timeout(timeout)?;
        Ok(())
    }

    /// Copies every change committed so far into the database file and
    /// syncs it, so that a power cut cannot take it back: with WAL and
    /// `synchronous = NORMAL`, the last commits are otherwise only in the
    /// log, not yet synced. Fails when a reader of an older state, or a
    /// writer, kept part of the log from being copied within the busy
    /// timeout.
    pub fn make_durable(&self) -> StoreResult<()> {
        let (busy, log, copied): (i64, i64, i64) =
            self.connection
                .query_row("PRAGMA wal_checkpoint(FULL)", [], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })?;
        if busy != 0 || log != copied {
            return Err(StoreError::Database(
                "another connection kept the changes from being written to the database file"
                    .to_owned(),
            ));
        }
        Ok(())
    }

    /// The schema version of the open database.
    pub fn schema_version(&self) -> StoreResult<u32> {
        migrations::user_version(&self.connection)
    }

    /// Whether the viewer fills the space around a picture with the
    /// picture blurred. On in a new library.
    pub fn viewer_blurred_fill(&self) -> StoreResult<bool> {
        Ok(self
            .connection
            .query_row("SELECT viewer_blurred_fill FROM preferences", [], |row| {
                row.get(0)
            })?)
    }

    pub fn set_viewer_blurred_fill(&mut self, on: bool) -> StoreResult<()> {
        self.connection
            .execute("UPDATE preferences SET viewer_blurred_fill = ?1", [on])?;
        Ok(())
    }

    /// Whether exported copies list their pictures' tags as keywords. Off
    /// in a new library.
    pub fn export_tags(&self) -> StoreResult<bool> {
        Ok(self
            .connection
            .query_row("SELECT export_tags FROM preferences", [], |row| row.get(0))?)
    }

    pub fn set_export_tags(&mut self, on: bool) -> StoreResult<()> {
        self.connection
            .execute("UPDATE preferences SET export_tags = ?1", [on])?;
        Ok(())
    }

    /// Whether exported copies, and those sent by e-mail or opened in
    /// another application, leave without their location. On in a new
    /// library.
    pub fn remove_location(&self) -> StoreResult<bool> {
        Ok(self
            .connection
            .query_row("SELECT remove_location FROM preferences", [], |row| {
                row.get(0)
            })?)
    }

    pub fn set_remove_location(&mut self, on: bool) -> StoreResult<()> {
        self.connection
            .execute("UPDATE preferences SET remove_location = ?1", [on])?;
        Ok(())
    }

    /// Whether exported copies carry no metadata at all. Off in a new
    /// library.
    pub fn remove_all_metadata(&self) -> StoreResult<bool> {
        Ok(self
            .connection
            .query_row("SELECT remove_all_metadata FROM preferences", [], |row| {
                row.get(0)
            })?)
    }

    pub fn set_remove_all_metadata(&mut self, on: bool) -> StoreResult<()> {
        self.connection
            .execute("UPDATE preferences SET remove_all_metadata = ?1", [on])?;
        Ok(())
    }

    /// Whether a video in the timeline plays in its thumbnail, muted,
    /// while the pointer rests on it. On in a new library.
    pub fn play_videos_on_hover(&self) -> StoreResult<bool> {
        Ok(self.connection.query_row(
            "SELECT play_videos_on_hover FROM preferences",
            [],
            |row| row.get(0),
        )?)
    }

    pub fn set_play_videos_on_hover(&mut self, on: bool) -> StoreResult<()> {
        self.connection
            .execute("UPDATE preferences SET play_videos_on_hover = ?1", [on])?;
        Ok(())
    }

    /// How much of the machine background work may use.
    pub fn background_usage(&self) -> StoreResult<glister_domain::BackgroundUsage> {
        let stored: i64 =
            self.connection
                .query_row("SELECT background_usage FROM preferences", [], |row| {
                    row.get(0)
                })?;
        use glister_domain::BackgroundUsage;
        Ok(match stored {
            0 => BackgroundUsage::Innocuous,
            2 => BackgroundUsage::Aggressive,
            _ => BackgroundUsage::Balanced,
        })
    }

    pub fn set_background_usage(
        &mut self,
        usage: glister_domain::BackgroundUsage,
    ) -> StoreResult<()> {
        use glister_domain::BackgroundUsage;
        let stored = match usage {
            BackgroundUsage::Innocuous => 0,
            BackgroundUsage::Balanced => 1,
            BackgroundUsage::Aggressive => 2,
        };
        self.connection
            .execute("UPDATE preferences SET background_usage = ?1", [stored])?;
        Ok(())
    }

    /// Whether a person's page opens on their faces rather than their
    /// photos, as last chosen. Off in a new library.
    pub fn person_page_faces(&self) -> StoreResult<bool> {
        Ok(self
            .connection
            .query_row("SELECT person_page_faces FROM preferences", [], |row| {
                row.get(0)
            })?)
    }

    pub fn set_person_page_faces(&mut self, on: bool) -> StoreResult<()> {
        self.connection
            .execute("UPDATE preferences SET person_page_faces = ?1", [on])?;
        Ok(())
    }

    /// Whether the grid shows each picture's tags, and its place, over its
    /// thumbnail: tags first. Both off in a new library.
    pub fn grid_labels(&self) -> StoreResult<(bool, bool)> {
        Ok(self.connection.query_row(
            "SELECT grid_tags, grid_places FROM preferences",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?)
    }

    pub fn set_grid_labels(&mut self, tags: bool, places: bool) -> StoreResult<()> {
        self.connection.execute(
            "UPDATE preferences SET grid_tags = ?1, grid_places = ?2",
            [tags, places],
        )?;
        Ok(())
    }

    /// How many kilometres across the map among a picture's facts shows,
    /// around the place: 1,000, 2,000 or 3,000. `None`, as in a new
    /// library, for the whole world.
    pub fn place_map_width_km(&self) -> StoreResult<Option<u32>> {
        let radius: u32 =
            self.connection
                .query_row("SELECT place_map_width_km FROM preferences", [], |row| {
                    row.get(0)
                })?;
        Ok((radius != 0).then_some(radius))
    }

    /// Fails on a width the map does not offer.
    pub fn set_place_map_width_km(&mut self, width_km: Option<u32>) -> StoreResult<()> {
        self.connection.execute(
            "UPDATE preferences SET place_map_width_km = ?1",
            [width_km.unwrap_or(0)],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
