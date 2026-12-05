// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Search: the items out of the Trash that match what the user typed.
//!
//! The query is split into words at spaces, and an item matches when it
//! matches every word. A word matches, ignoring case and accents, when it
//! appears anywhere in:
//!
//! - the item's title, comment, camera make and model, or file name;
//! - "photo" or "video", and the names of its capture modes ("panorama",
//!   "motion photo", "ultra hdr"...);
//! - the path of one of its tags, from the top ("France" then "Paris"
//!   for Paris under France, so "france" finds Paris's items);
//! - the name of one of its albums, or of its event;
//! - the name of its place, of that place's region or of its country,
//!   once named (`crate::places`).
//!
//! A word that is a date, `2019`, `2019-07` or `2019-07-14`, also matches
//! the items captured that year, month or day, and a range of two,
//! `2019-07..2020`, those captured from the start of the first to the end
//! of the second; either end may be left out (`2019..`). Items without a
//! capture date have no date to match.
//!
//! Nothing is stored for it but each item's place key: the items' text is
//! folded as SQLite reads each row ([`MATCHES`], a function made in Rust),
//! so it can never be stale, and the names of tags, albums, events and
//! places, which are few, are matched here first. Looking each item's
//! place up as a search runs would cost tens of milliseconds, so the key
//! is stored, and cleared whenever the item's location changes.

use std::{collections::HashMap, ffi::OsStr, os::unix::ffi::OsStrExt, path::Path, rc::Rc};

use glister_domain::{CaptureModes, MediaItemId};
use jiff::{
    ToSpan,
    civil::{Date, Time},
    tz::Offset,
};
use rusqlite::{
    Connection, ToSql,
    functions::FunctionFlags,
    types::{Value, ValueRef},
    vtab::array::Array,
};
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

use crate::{LibraryStore, StoreResult, codec::id_from_db};

/// The SQL function telling whether a word, folded, is in an item's text:
/// its title, comment, camera make and model, file name (from its
/// relative path), kind and capture modes, folded, one per line, so no
/// word matches across two of them.
const MATCHES: &str = "glister_search_matches";

/// The capture modes' names, as the hover card's badges say them.
const MODE_NAMES: [(CaptureModes, &str); 6] = [
    (CaptureModes::ULTRA_HDR, "ultra hdr"),
    (CaptureModes::MOTION_PHOTO, "motion photo"),
    (CaptureModes::NIGHT, "night sight"),
    (CaptureModes::PORTRAIT, "portrait"),
    (CaptureModes::PANORAMA, "panorama"),
    (CaptureModes::SCREENSHOT, "screenshot"),
];

/// `text` in lower case and without accents: "Été" → "ete". Letters
/// that are not a base letter and a mark, such as "ß" or "œ", stay.
pub fn fold(text: &str) -> String {
    let mut folded = String::with_capacity(text.len());
    fold_into(text, &mut folded);
    folded
}

/// [`fold`], onto the end of `folded`: SQLite calls the search's function
/// once per item, and most text is ASCII, which this lowers in place.
fn fold_into(text: &str, folded: &mut String) {
    if text.is_ascii() {
        let start = folded.len();
        folded.push_str(text);
        folded[start..].make_ascii_lowercase();
        return;
    }
    let lower: String = text.chars().flat_map(char::to_lowercase).collect();
    folded.extend(
        lower
            .nfkd()
            .filter(|character| !is_combining_mark(*character)),
    );
}

/// One word of a query.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Word {
    /// Folded.
    text: String,
    /// The wall-clock seconds it spans, from the first to before the
    /// last, when it is a date.
    dates: Option<(i64, i64)>,
}

/// The words of `query`, folded, each once.
fn words(query: &str) -> Vec<Word> {
    let mut words: Vec<Word> = Vec::new();
    for text in query.split_whitespace().map(fold) {
        if words.iter().all(|word| word.text != text) {
            let dates = dates(&text);
            words.push(Word { text, dates });
        }
    }
    words
}

/// The wall-clock seconds `word` spans if it is a date or a range of
/// dates. A range, `2019-07..2020`, runs from the start of its first
/// [`period`] to the end of its last; either may be left out (`2019..`,
/// `..2019-07`), and one written backwards is turned around.
fn dates(word: &str) -> Option<(i64, i64)> {
    let Some((first, last)) = word.split_once("..") else {
        return period(word);
    };
    if first.is_empty() && last.is_empty() {
        return None;
    }
    // An open end reaches as far as seconds go.
    let first = if first.is_empty() {
        (i64::MIN, i64::MIN)
    } else {
        period(first)?
    };
    let last = if last.is_empty() {
        (i64::MAX, i64::MAX)
    } else {
        period(last)?
    };
    if first.0 < last.1 {
        Some((first.0, last.1))
    } else {
        Some((last.0, first.1))
    }
}

/// The wall-clock seconds a year (`2019`), a month (`2019-07`) or a day
/// (`2019-07-14`) spans.
fn period(word: &str) -> Option<(i64, i64)> {
    let parts: Vec<&str> = word.split('-').collect();
    let well_formed = parts.len() <= 3
        && parts.iter().zip([4, 2, 2]).all(|(part, digits)| {
            part.len() == digits && part.bytes().all(|byte| byte.is_ascii_digit())
        });
    if !well_formed {
        return None;
    }
    let numbers: Vec<i16> = parts
        .iter()
        .map(|part| part.parse().ok())
        .collect::<Option<_>>()?;
    let small = |number: i16| i8::try_from(number).ok();
    let (first, span) = match numbers[..] {
        [year] => (Date::new(year, 1, 1), 1.year()),
        [year, month] => (Date::new(year, small(month)?, 1), 1.month()),
        [year, month, day] => (Date::new(year, small(month)?, small(day)?), 1.day()),
        _ => return None,
    };
    let first = first.ok()?;
    let seconds = |date: Date| {
        Offset::UTC
            .to_timestamp(date.to_datetime(Time::midnight()))
            .ok()
            .map(|timestamp| timestamp.as_second())
    };
    let start = seconds(first)?;
    // After the last day jiff knows, there is nothing to stop before.
    let end = first
        .checked_add(span)
        .ok()
        .and_then(seconds)
        .unwrap_or(i64::MAX);
    Some((start, end))
}

/// Registers [`MATCHES`] on `connection`.
pub(crate) fn register(connection: &Connection) -> rusqlite::Result<()> {
    connection.create_scalar_function(
        MATCHES,
        8,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |context| {
            let ValueRef::Text(word) = context.get_raw(0) else {
                return Ok(false);
            };
            let mut text = String::with_capacity(128);
            for index in 1..5 {
                if let ValueRef::Text(bytes) = context.get_raw(index) {
                    fold_into(&String::from_utf8_lossy(bytes), &mut text);
                    text.push('\n');
                }
            }
            if let ValueRef::Blob(path) = context.get_raw(5) {
                let name = Path::new(OsStr::from_bytes(path))
                    .file_name()
                    .map_or(path, OsStrExt::as_bytes);
                fold_into(&String::from_utf8_lossy(name), &mut text);
                text.push('\n');
            }
            text.push_str(if context.get::<i64>(6)? == 1 {
                "video\n"
            } else {
                "photo\n"
            });
            let modes = CaptureModes::from_bits(context.get::<u32>(7)?);
            for (mode, name) in MODE_NAMES {
                if modes.contains(mode) {
                    text.push_str(name);
                    text.push('\n');
                }
            }
            Ok(text.contains(&*String::from_utf8_lossy(word)))
        },
    )
}

/// The ids among `names` whose folded name holds `word`.
fn named(names: &[(i64, String)], word: &str) -> Array {
    Rc::new(
        names
            .iter()
            .filter(|(_, name)| name.contains(word))
            .map(|(id, _)| Value::from(*id))
            .collect(),
    )
}

impl LibraryStore {
    /// The items out of the Trash that match `query`, as the module says,
    /// in no particular order; none for a query without a word.
    pub fn search(&self, query: &str) -> StoreResult<Vec<MediaItemId>> {
        let words = words(query);
        if words.is_empty() {
            return Ok(Vec::new());
        }
        let tags = self.folded_tag_paths()?;
        let albums = self.folded_names("SELECT id, name FROM albums")?;
        let events = self.folded_names("SELECT id, name FROM events WHERE name IS NOT NULL")?;
        let places = self.place_names()?;

        // NOT INDEXED: through the timeline's index, which holds only the
        // items out of the Trash, SQLite would look each row up (30 ms at
        // 52,000 items, against 3 ms for the table read in order).
        let mut sql =
            String::from("SELECT id FROM media_items NOT INDEXED WHERE trashed_at_unix IS NULL");
        let mut parameters: Vec<Box<dyn ToSql>> = Vec::new();
        for word in words {
            let mut parameter = |value: Box<dyn ToSql>| {
                parameters.push(value);
                parameters.len()
            };
            let text = parameter(Box::new(word.text.clone()));
            sql += &format!(
                " AND ({MATCHES}(?{text}, title, comment, camera_make, camera_model, \
                 relative_path, kind, capture_modes)"
            );
            let tags = parameter(Box::new(named(&tags, &word.text)));
            sql += &format!(
                " OR id IN (SELECT item_id FROM item_tags WHERE tag_id IN rarray(?{tags}))"
            );
            let albums = parameter(Box::new(named(&albums, &word.text)));
            sql += &format!(
                " OR id IN (SELECT item_id FROM album_items WHERE album_id IN rarray(?{albums}))"
            );
            let events = parameter(Box::new(named(&events, &word.text)));
            sql += &format!(" OR event_id IN rarray(?{events})");
            let places = named(&places, &word.text);
            if !places.is_empty() {
                let places = parameter(Box::new(places));
                sql += &format!(" OR place_id IN rarray(?{places})");
            }
            if let Some((start, end)) = word.dates {
                let start = parameter(Box::new(start));
                let end = parameter(Box::new(end));
                sql += &format!(" OR (captured_local >= ?{start} AND captured_local < ?{end})");
            }
            sql += ")";
        }
        let mut statement = self.connection.prepare(&sql)?;
        let items = statement
            .query_map(rusqlite::params_from_iter(parameters), |row| {
                id_from_db(row, 0, MediaItemId::new)
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(items)
    }

    /// Every place's id with its name, region and country, folded and one
    /// per line (`crate::places`).
    fn place_names(&self) -> StoreResult<Vec<(i64, String)>> {
        let mut statement = self
            .connection
            .prepare_cached("SELECT id, folded FROM places")?;
        let names = statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(names)
    }

    /// Every `(id, name)` `sql` reads, the names folded.
    fn folded_names(&self, sql: &str) -> StoreResult<Vec<(i64, String)>> {
        let mut statement = self.connection.prepare_cached(sql)?;
        let names = statement
            .query_map([], |row| Ok((row.get(0)?, fold(&row.get::<_, String>(1)?))))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(names)
    }

    /// Every tag's id with its path from the top, its names folded and
    /// one per line: "france\nparis".
    fn folded_tag_paths(&self) -> StoreResult<Vec<(i64, String)>> {
        let mut statement = self
            .connection
            .prepare_cached("SELECT id, parent_id, name FROM tags")?;
        let tags: HashMap<i64, (Option<i64>, String)> = statement
            .query_map([], |row| {
                Ok((row.get(0)?, (row.get(1)?, fold(&row.get::<_, String>(2)?))))
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(tags
            .iter()
            .map(|(id, (parent, name))| {
                let mut path = vec![name.as_str()];
                let mut parent = *parent;
                // A tree has fewer levels than tags: a loop would end there.
                while let Some((above, name)) = parent
                    .filter(|_| path.len() <= tags.len())
                    .and_then(|parent| tags.get(&parent))
                {
                    path.push(name);
                    parent = *above;
                }
                path.reverse();
                (*id, path.join("\n"))
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use glister_domain::{
        Album, CaptureFacts, CaptureTime, Event, LocalDateTime, MediaItem, MediaKind, Orientation,
        PixelSize, RelativePath, Tag,
    };

    use super::*;

    /// Wall-clock seconds at the start of a day.
    fn day(year: i16, month: i8, day: i8) -> i64 {
        Offset::UTC
            .to_timestamp(jiff::civil::date(year, month, day).at(0, 0, 0, 0))
            .expect("in range")
            .as_second()
    }

    fn photo(path: &str, captured: Option<i64>) -> MediaItem {
        MediaItem {
            kind: MediaKind::Photo,
            path: RelativePath::new(path).expect("relative path"),
            file_size: 1_000,
            mime_type: "image/jpeg".to_owned(),
            captured: captured.map(|seconds| CaptureTime {
                local: LocalDateTime::from_seconds(seconds),
                utc_offset: None,
            }),
            imported_at_unix: day(2026, 12, 1),
            import_batch: day(2026, 12, 1),
            pixel_size: PixelSize::new(400, 300),
            orientation: Orientation::Normal,
            video_duration: None,
            favourite: false,
            hidden: false,
            trashed_at_unix: None,
            title: None,
            comment: None,
            event: None,
            facts: CaptureFacts::default(),
        }
    }

    /// What `query` finds, by the items' place in `ids`.
    fn found(store: &LibraryStore, ids: &[MediaItemId], query: &str) -> Vec<usize> {
        let mut found: Vec<usize> = store
            .search(query)
            .expect("a search")
            .into_iter()
            .map(|id| ids.iter().position(|known| *known == id).expect("known"))
            .collect();
        found.sort_unstable();
        found
    }

    #[test]
    fn a_word_matches_titles_comments_cameras_and_file_names_ignoring_case_and_accents() {
        let mut store = LibraryStore::open_in_memory().expect("store");
        let ids = store
            .insert_items(&[
                MediaItem {
                    title: Some("Été à Évian".to_owned()),
                    ..photo("2019/07/14/a.jpg", Some(day(2019, 7, 14)))
                },
                MediaItem {
                    comment: Some("Chez GRAND-MÈRE".to_owned()),
                    ..photo("2019/07/14/b.jpg", Some(day(2019, 7, 14)))
                },
                MediaItem {
                    facts: CaptureFacts {
                        camera_make: Some("Google".to_owned()),
                        camera_model: Some("Pixel 9 Pro".to_owned()),
                        ..CaptureFacts::default()
                    },
                    ..photo("2019/07/14/c.jpg", Some(day(2019, 7, 14)))
                },
                photo("Vacances Évian/PXL_20190714.JPG", Some(day(2019, 7, 14))),
            ])
            .expect("insert");

        assert_eq!(found(&store, &ids, "ÉTÉ"), [0]);
        assert_eq!(
            found(&store, &ids, "evian"),
            [0],
            "the folder is not searched"
        );
        assert_eq!(found(&store, &ids, "grand-mere"), [1]);
        assert_eq!(found(&store, &ids, "pixel 9"), [2]);
        assert_eq!(found(&store, &ids, "GOOGLE"), [2]);
        assert_eq!(found(&store, &ids, "pxl_2019"), [3]);
        assert_eq!(found(&store, &ids, ".jpg"), [0, 1, 2, 3]);
        // Every word must match, and no word spans two fields.
        assert_eq!(found(&store, &ids, "google pro"), [2]);
        assert_eq!(found(&store, &ids, "google ete"), Vec::<usize>::new());
        assert_eq!(found(&store, &ids, "proc.jpg"), Vec::<usize>::new());
        assert_eq!(found(&store, &ids, "   "), Vec::<usize>::new());
        assert_eq!(found(&store, &ids, ""), Vec::<usize>::new());
    }

    #[test]
    fn tags_match_by_their_path_and_albums_and_events_by_name() {
        let mut store = LibraryStore::open_in_memory().expect("store");
        let event = store
            .insert_event(&Event {
                name: Some("Fête de la musique".to_owned()),
                key_item: None,
            })
            .expect("event");
        let ids = store
            .insert_items(&[
                photo("a.jpg", Some(day(2019, 6, 21))),
                photo("b.jpg", Some(day(2019, 6, 21))),
                MediaItem {
                    event: Some(event),
                    ..photo("c.jpg", Some(day(2019, 6, 21)))
                },
                photo("d.jpg", Some(day(2019, 6, 21))),
            ])
            .expect("insert");
        let france = store
            .create_tag(
                &Tag {
                    name: "France".to_owned(),
                    parent: None,
                },
                &[ids[0]],
            )
            .expect("tag");
        store
            .create_tag(
                &Tag {
                    name: "Paris".to_owned(),
                    parent: Some(france),
                },
                &[ids[1]],
            )
            .expect("tag");
        store
            .create_album(
                &Album {
                    name: "Best of".to_owned(),
                    query: None,
                },
                &[ids[3]],
            )
            .expect("album");

        assert_eq!(
            found(&store, &ids, "france"),
            [0, 1],
            "Paris is under France"
        );
        assert_eq!(found(&store, &ids, "paris"), [1]);
        assert_eq!(found(&store, &ids, "france paris"), [1]);
        assert_eq!(found(&store, &ids, "fete"), [2]);
        assert_eq!(found(&store, &ids, "BEST"), [3]);
    }

    #[test]
    fn a_date_matches_its_year_month_or_day_and_the_text() {
        let mut store = LibraryStore::open_in_memory().expect("store");
        let ids = store
            .insert_items(&[
                photo("a.jpg", Some(day(2019, 7, 14))),
                photo("b.jpg", Some(day(2019, 7, 15) - 1)),
                photo("c.jpg", Some(day(2019, 8, 1))),
                photo("d.jpg", Some(day(2020, 1, 1))),
                photo("e.jpg", Some(day(2018, 12, 31))),
                // Without a capture date: placed at its import, in 2026.
                photo("f.jpg", None),
                photo("IMG_2019.jpg", Some(day(2010, 1, 1))),
            ])
            .expect("insert");

        assert_eq!(found(&store, &ids, "2019"), [0, 1, 2, 6]);
        assert_eq!(found(&store, &ids, "2019-07"), [0, 1]);
        assert_eq!(found(&store, &ids, "2019-07-14"), [0, 1]);
        assert_eq!(found(&store, &ids, "2019-08-01"), [2]);
        assert_eq!(found(&store, &ids, "2026"), Vec::<usize>::new());
        assert_eq!(found(&store, &ids, "2019 2020"), Vec::<usize>::new());
        assert_eq!(found(&store, &ids, "2019-02-30"), Vec::<usize>::new());
    }

    #[test]
    fn a_date_range_matches_from_the_start_of_its_first_date_to_the_end_of_its_last() {
        let mut store = LibraryStore::open_in_memory().expect("store");
        let ids = store
            .insert_items(&[
                photo("a.jpg", Some(day(2019, 7, 1) - 1)),
                photo("b.jpg", Some(day(2019, 7, 1))),
                photo("c.jpg", Some(day(2020, 4, 1) - 1)),
                photo("d.jpg", Some(day(2020, 4, 1))),
                photo("e.jpg", None),
                MediaItem {
                    title: Some("Beach 2019..abc".to_owned()),
                    ..photo("f.jpg", Some(day(2019, 8, 1)))
                },
            ])
            .expect("insert");

        assert_eq!(found(&store, &ids, "2019-07..2020-03"), [1, 2, 5]);
        assert_eq!(found(&store, &ids, "2020-03..2019-07"), [1, 2, 5]);
        assert_eq!(found(&store, &ids, "..2019-06"), [0]);
        assert_eq!(found(&store, &ids, "2020-04.."), [3]);
        assert_eq!(found(&store, &ids, "2019-07..2020-03 beach"), [5]);
        // Not a range: a text word, as any other.
        assert_eq!(found(&store, &ids, "2019..abc"), [5]);
        assert_eq!(found(&store, &ids, "2019-13..2020"), Vec::<usize>::new());
    }

    #[test]
    fn kinds_and_capture_modes_match_by_name() {
        let mut store = LibraryStore::open_in_memory().expect("store");
        let ids = store
            .insert_items(&[
                photo("a.jpg", Some(day(2019, 1, 1))),
                MediaItem {
                    kind: MediaKind::Video,
                    mime_type: "video/mp4".to_owned(),
                    ..photo("b.mp4", Some(day(2019, 1, 1)))
                },
                MediaItem {
                    facts: CaptureFacts {
                        modes: CaptureModes::PANORAMA.union(CaptureModes::MOTION_PHOTO),
                        ..CaptureFacts::default()
                    },
                    ..photo("c.jpg", Some(day(2019, 1, 1)))
                },
            ])
            .expect("insert");

        assert_eq!(found(&store, &ids, "video"), [1]);
        assert_eq!(found(&store, &ids, "photo"), [0, 2]);
        assert_eq!(found(&store, &ids, "panorama"), [2]);
        assert_eq!(found(&store, &ids, "motion"), [2]);
    }

    #[test]
    fn search_follows_changes_and_leaves_out_the_trash() {
        let mut store = LibraryStore::open_in_memory().expect("store");
        let ids = store
            .insert_items(&[
                photo("a.jpg", Some(day(2019, 1, 1))),
                photo("b.jpg", Some(day(2019, 1, 1))),
            ])
            .expect("insert");
        let tag = store
            .create_tag(
                &Tag {
                    name: "Beach".to_owned(),
                    parent: None,
                },
                &[ids[0]],
            )
            .expect("tag");
        let album = store
            .create_album(
                &Album {
                    name: "Holidays".to_owned(),
                    query: None,
                },
                &[ids[1]],
            )
            .expect("album");
        assert_eq!(found(&store, &ids, "beach"), [0]);
        assert_eq!(found(&store, &ids, "holidays"), [1]);

        store.add_tag(tag, &[ids[1]]).expect("tagged");
        assert_eq!(found(&store, &ids, "beach"), [0, 1]);
        store.remove_tag(tag, &[ids[0]]).expect("untagged");
        assert_eq!(found(&store, &ids, "beach"), [1]);
        store.rename_tag(tag, "Plage").expect("renamed");
        assert_eq!(found(&store, &ids, "beach"), Vec::<usize>::new());
        assert_eq!(found(&store, &ids, "plage"), [1]);

        store.add_to_album(album, &[ids[0]]).expect("added");
        assert_eq!(found(&store, &ids, "holidays"), [0, 1]);
        store.rename_album(album, "Vacances").expect("renamed");
        assert_eq!(found(&store, &ids, "vacances"), [0, 1]);
        store.delete_album(album).expect("deleted");
        assert_eq!(found(&store, &ids, "vacances"), Vec::<usize>::new());

        store
            .connection
            .execute(
                "UPDATE media_items SET title = 'Sunset' WHERE id = ?1",
                [ids[0].get()],
            )
            .expect("titled");
        assert_eq!(found(&store, &ids, "sunset"), [0]);

        store.move_to_trash(&[ids[0]], 1).expect("trashed");
        assert_eq!(found(&store, &ids, "sunset"), Vec::<usize>::new());
        assert_eq!(found(&store, &ids, "2019"), [1]);
        store.restore_from_trash(&[ids[0]]).expect("restored");
        assert_eq!(found(&store, &ids, "sunset"), [0]);
    }

    #[test]
    fn places_match_by_name_region_and_country_once_named() {
        use crate::places::tests::{located, places};

        let mut store = LibraryStore::open_in_memory().expect("store");
        let ids = store
            .insert_items(&[
                located("a.jpg", Some((48.86, 2.35))),
                located("b.jpg", Some((45.76, 4.84))),
                located("c.jpg", Some((64.14, -21.9))),
                located("d.jpg", None),
            ])
            .expect("insert");
        assert_eq!(found(&store, &ids, "france"), Vec::<usize>::new());

        store.set_places(places(), "index").expect("places");
        store.name_places(100).expect("named");
        assert_eq!(found(&store, &ids, "PARIS"), [0], "by place");
        assert_eq!(found(&store, &ids, "rhone"), [1], "by region, folded");
        assert_eq!(found(&store, &ids, "france"), [0, 1], "by country");
        assert_eq!(found(&store, &ids, "reykjavik iceland"), [2]);
        assert_eq!(found(&store, &ids, "paris lyon"), Vec::<usize>::new());
        // No word spans the place's name and its region.
        assert_eq!(found(&store, &ids, "parisile"), Vec::<usize>::new());
    }

    #[test]
    fn folding_drops_case_and_accents() {
        assert_eq!(fold("Été à Évian"), "ete a evian");
        assert_eq!(fold("ÇA"), "ca");
        assert_eq!(fold("IMG_0001.JPG"), "img_0001.jpg");
        assert_eq!(fold("Ångström"), "angstrom");
    }

    #[test]
    fn words_are_folded_once_each_and_dates_span_their_period() {
        let words = words("  Paris  paris 2019 ");
        assert_eq!(words.len(), 2);
        assert_eq!(words[0].text, "paris");
        assert_eq!(words[0].dates, None);
        let seconds = |year, month, day| {
            Offset::UTC
                .to_timestamp(jiff::civil::date(year, month, day).at(0, 0, 0, 0))
                .expect("in range")
                .as_second()
        };
        assert_eq!(
            words[1].dates,
            Some((seconds(2019, 1, 1), seconds(2020, 1, 1)))
        );
        assert_eq!(
            dates("2019-12"),
            Some((seconds(2019, 12, 1), seconds(2020, 1, 1)))
        );
        assert_eq!(
            dates("2020-02-29"),
            Some((seconds(2020, 2, 29), seconds(2020, 3, 1)))
        );
        for not_a_date in [
            "201",
            "20190",
            "2019-7",
            "2019-13",
            "2019-02-30",
            "2019-07-14-1",
            "2019-",
            "abcd",
            "+019",
        ] {
            assert_eq!(dates(not_a_date), None, "{not_a_date}");
        }
        assert_eq!(dates("9999").map(|(_, end)| end), Some(i64::MAX));
    }

    #[test]
    fn a_range_spans_any_two_dates_either_way_round_with_open_ends() {
        let seconds = |year, month, day| {
            Offset::UTC
                .to_timestamp(jiff::civil::date(year, month, day).at(0, 0, 0, 0))
                .expect("in range")
                .as_second()
        };
        assert_eq!(
            dates("2019..2021"),
            Some((seconds(2019, 1, 1), seconds(2022, 1, 1)))
        );
        assert_eq!(
            dates("2019-07..2020-03"),
            Some((seconds(2019, 7, 1), seconds(2020, 4, 1)))
        );
        assert_eq!(
            dates("2019-07-14..2019-08"),
            Some((seconds(2019, 7, 14), seconds(2019, 9, 1)))
        );
        assert_eq!(
            dates("2019..2019-07-14"),
            Some((seconds(2019, 1, 1), seconds(2019, 7, 15)))
        );
        assert_eq!(dates("2021..2019"), dates("2019..2021"));
        assert_eq!(dates("2019-08..2019-07-14"), dates("2019-07-14..2019-08"));
        assert_eq!(dates("2019.."), Some((seconds(2019, 1, 1), i64::MAX)));
        assert_eq!(dates("..2019-07"), Some((i64::MIN, seconds(2019, 8, 1))));
        for not_a_range in [
            "2019..abc",
            "abc..2019",
            "..",
            "...",
            "2019...2020",
            "2019..2020..2021",
            "2019-13..2020",
            "2019.2020",
        ] {
            assert_eq!(dates(not_a_range), None, "{not_a_range}");
        }
    }
}
