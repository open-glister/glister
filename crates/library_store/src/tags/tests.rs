// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

use glister_domain::{CaptureFacts, MediaItem, MediaKind, Orientation, PixelSize, RelativePath};

use super::*;
use crate::{KeywordsWritten, SidecarKeywords};

fn photo(index: u64) -> MediaItem {
    MediaItem {
        kind: MediaKind::Photo,
        path: RelativePath::new(format!("{index}.jpg")).expect("relative path"),
        file_size: 1,
        mime_type: "image/jpeg".to_owned(),
        captured: None,
        imported_at_unix: index as i64,
        import_batch: index as i64,
        pixel_size: PixelSize::new(4000, 3000),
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

/// A library of `count` photos, the timeline listing the last first.
fn library(count: u64) -> (LibraryStore, Vec<MediaItemId>) {
    let mut store = LibraryStore::open_in_memory().expect("store");
    let items: Vec<MediaItem> = (1..=count).map(photo).collect();
    let ids = store.insert_items(&items).expect("insert");
    (store, ids)
}

fn tag(name: &str, parent: Option<TagId>) -> Tag {
    Tag {
        name: name.to_owned(),
        parent,
    }
}

fn create(store: &mut LibraryStore, name: &str, parent: Option<TagId>) -> TagId {
    store.create_tag(&tag(name, parent), &[]).expect("tag")
}

/// Each tag's name, indented by its depth, with its count.
fn listed(store: &LibraryStore) -> Vec<(String, u32)> {
    let tags = store.tags().expect("tags");
    let depth = |summary: &TagSummary| {
        std::iter::successors(summary.parent, |parent| {
            tags.iter().find(|tag| tag.id == *parent)?.parent
        })
        .count()
    };
    tags.iter()
        .map(|summary| {
            (
                format!("{}{}", "  ".repeat(depth(summary)), summary.name),
                summary.item_count,
            )
        })
        .collect()
}

/// Shotwell gave `items` the tag it names `name`, which became `tag`, as
/// an import records it: the items are not marked changed in Glister.
fn from_shotwell(store: &LibraryStore, tag: TagId, name: &str, items: &[MediaItemId]) {
    let path = crate::shotwell::shotwell_levels(name).join("|");
    store
        .connection
        .execute(
            "INSERT INTO shotwell_tags (name, path, tag_id) VALUES (?1, ?2, ?3) \
             ON CONFLICT DO NOTHING",
            params![name, path, tag.get()],
        )
        .expect("Shotwell tag");
    for item in items {
        store
            .connection
            .execute(
                "INSERT INTO shotwell_item_tags (item_id, name) VALUES (?1, ?2)",
                params![item.get(), name],
            )
            .expect("from Shotwell");
        store
            .connection
            .execute(
                "UPDATE media_items SET sidecar_mirror = 0 WHERE id = ?1",
                [item.get()],
            )
            .expect("not changed in Glister");
    }
}

/// What Shotwell gave each item, and the tag each Shotwell name maps to.
fn shotwell_links(store: &LibraryStore) -> Vec<(String, i64, Option<i64>)> {
    store
        .connection
        .prepare(
            "SELECT name, item_id, tag_id FROM shotwell_item_tags JOIN shotwell_tags USING (name) \
             ORDER BY name, item_id",
        )
        .expect("prepare")
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .expect("query")
        .collect::<rusqlite::Result<_>>()
        .expect("links")
}

#[test]
fn tags_list_as_a_tree_by_name_with_their_own_counts() {
    let (mut store, ids) = library(3);
    store.move_to_trash(&ids[2..], 1).expect("trash");
    let places = create(&mut store, "Places", None);
    let paris = create(&mut store, "Paris", Some(places));
    create(&mut store, "beach", Some(places));
    let apple = create(&mut store, "apple", None);
    create(&mut store, "Zebra", None);
    store.add_tag(paris, &ids).expect("paris");
    store.add_tag(apple, &ids[..1]).expect("apple");

    assert_eq!(
        listed(&store),
        [
            ("apple".to_owned(), 1),
            ("Places".to_owned(), 0),
            ("  beach".to_owned(), 0),
            // The trashed one does not count.
            ("  Paris".to_owned(), 2),
            ("Zebra".to_owned(), 0),
        ]
    );
    assert_eq!(store.tag_items(paris), Ok(vec![ids[1], ids[0]]));
    // A parent's page shows its own items: none here.
    assert_eq!(store.tag_items(places), Ok(Vec::new()));
    // Deleting "Places" takes it, and "Paris", off three items, the one
    // in the Trash included.
    assert_eq!(store.tagged_count(places), Ok(3));
    assert_eq!(
        store.item_tag_names(ids[0]),
        Ok(vec!["apple".to_owned(), "Paris".to_owned()])
    );
}

#[test]
fn a_name_is_unique_beside_its_own_and_never_empty() {
    let (mut store, ids) = library(2);
    let places = create(&mut store, "Places", None);
    let paris = store
        .create_tag(&tag("Paris", Some(places)), &ids)
        .expect("Paris");
    assert_eq!(store.tag_items(paris).expect("items").len(), 2);

    // Paris elsewhere is another tag; beside the first, it is refused.
    create(&mut store, "Paris", None);
    assert_eq!(
        store.create_tag(&tag("Paris", Some(places)), &[]),
        Err(StoreError::TagExists("Paris".to_owned()))
    );
    for name in ["", "  "] {
        assert_eq!(
            store.create_tag(&tag(name, None), &[]),
            Err(StoreError::InvalidTagName(name.to_owned()))
        );
    }
    let gone = TagId::new(999).expect("id");
    assert_eq!(
        store.create_tag(&tag("Lyon", Some(gone)), &[]),
        Err(StoreError::UnknownTag(gone))
    );

    // A rename follows the same rules; keeping its own name is no clash.
    let lyon = create(&mut store, "Lyon", Some(places));
    assert_eq!(
        store.rename_tag(lyon, "Paris"),
        Err(StoreError::TagExists("Paris".to_owned()))
    );
    assert_eq!(store.rename_tag(lyon, "Lyon"), Ok(()));
    assert_eq!(store.rename_tag(lyon, "Lyon 2e"), Ok(()));
    // A name the user may not type (`|`) is a name all the same: an
    // imported one, or one an undo brings back.
    assert_eq!(store.rename_tag(lyon, "In|Out"), Ok(()));
    let deleted = store.delete_tag(lyon).expect("deleted");
    assert_eq!(store.restore_tags(&deleted), Ok(Vec::new()));
    assert_eq!(store.rename_tag(lyon, "Lyon 2e"), Ok(()));
    assert_eq!(
        store.rename_tag(gone, "x"),
        Err(StoreError::UnknownTag(gone))
    );
    assert_eq!(
        listed(&store),
        [
            ("Paris".to_owned(), 0),
            ("Places".to_owned(), 0),
            ("  Lyon 2e".to_owned(), 0),
            ("  Paris".to_owned(), 2),
        ]
    );
}

#[test]
fn adding_and_removing_report_the_items_that_changed() {
    let (mut store, ids) = library(3);
    let trip = create(&mut store, "Trip", None);
    let gone = MediaItemId::new(999).expect("id");

    assert_eq!(store.add_tag(trip, &ids[..2]), Ok(vec![ids[0], ids[1]]));
    // Those carrying it already, and those gone, did not change.
    assert_eq!(
        store.add_tag(trip, &[ids[1], ids[2], gone]),
        Ok(vec![ids[2]])
    );
    let mut removed = store
        .remove_tag(trip, &[ids[0], ids[2], gone])
        .expect("removed");
    removed.sort_unstable();
    assert_eq!(removed, [ids[0], ids[2]]);
    assert_eq!(store.remove_tag(trip, &[ids[0]]), Ok(Vec::new()));
    assert_eq!(store.tag_items(trip), Ok(vec![ids[1]]));

    let unknown = TagId::new(999).expect("id");
    assert_eq!(
        store.add_tag(unknown, &ids),
        Err(StoreError::UnknownTag(unknown))
    );
    assert_eq!(
        store.remove_tag(unknown, &ids),
        Err(StoreError::UnknownTag(unknown))
    );
}

#[test]
fn a_deleted_tag_comes_back_with_its_id_its_sub_tags_and_their_items() {
    let (mut store, ids) = library(4);
    let places = create(&mut store, "Places", None);
    let paris = create(&mut store, "Paris", Some(places));
    let louvre = create(&mut store, "Louvre", Some(paris));
    let other = create(&mut store, "Other", None);
    store.add_tag(places, &ids[..2]).expect("places");
    store.add_tag(paris, &ids[1..3]).expect("paris");
    store.add_tag(louvre, &ids[3..]).expect("louvre");
    store.add_tag(other, &ids).expect("other");
    from_shotwell(&store, places, "/Places", &ids[..1]);
    from_shotwell(&store, other, "Other", &ids[..1]);
    let listed_before = listed(&store);
    let shotwell_before = shotwell_links(&store);

    let deleted = store.delete_tag(places).expect("deleted");

    assert_eq!(
        deleted,
        [
            DeletedTag {
                id: places,
                tag: tag("Places", None),
                items: ids[..2].to_vec(),
                shotwell_names: vec!["/Places".to_owned()],
            },
            DeletedTag {
                id: paris,
                tag: tag("Paris", Some(places)),
                items: ids[1..3].to_vec(),
                shotwell_names: Vec::new(),
            },
            DeletedTag {
                id: louvre,
                tag: tag("Louvre", Some(paris)),
                items: ids[3..].to_vec(),
                shotwell_names: Vec::new(),
            },
        ]
    );
    // The items stay, with their other tags, and what Shotwell gave them
    // is still known; its name for the tag maps to nothing.
    assert_eq!(listed(&store), [("Other".to_owned(), 4)]);
    assert_eq!(
        shotwell_links(&store),
        [
            ("/Places".to_owned(), ids[0].get(), None),
            ("Other".to_owned(), ids[0].get(), Some(other.get())),
        ]
    );
    assert_eq!(store.timeline().expect("timeline").len(), 4);
    assert_eq!(
        store.delete_tag(places),
        Err(StoreError::UnknownTag(places))
    );

    let mut restored = store.restore_tags(&deleted).expect("restored");
    restored.sort_unstable();
    assert_eq!(restored, ids);
    assert_eq!(listed(&store), listed_before);
    assert_eq!(shotwell_links(&store), shotwell_before);
    assert_eq!(store.tag_items(louvre), Ok(vec![ids[3]]));
    // Restored already: it cannot come back twice.
    assert!(store.restore_tags(&deleted).is_err());
}

#[test]
fn a_restored_tag_skips_items_gone_and_never_takes_a_new_tags_place() {
    let (mut store, ids) = library(2);
    let trip = store.create_tag(&tag("Trip", None), &ids).expect("trip");
    let deleted = store.delete_tag(trip).expect("deleted");
    // Ids are never reused.
    let next = create(&mut store, "Next", None);
    assert!(next.get() > trip.get());
    store.move_to_trash(&ids[1..], 1).expect("trash");
    assert_eq!(
        store.delete_from_trash(&ids[1..], |_, _| true),
        Ok(vec![ids[1]])
    );

    assert_eq!(store.restore_tags(&deleted), Ok(vec![ids[0]]));
    assert_eq!(store.tag_items(trip), Ok(vec![ids[0]]));

    // A tag of the same name made meanwhile keeps its place.
    let deleted = store.delete_tag(trip).expect("deleted again");
    create(&mut store, "Trip", None);
    assert_eq!(
        store.restore_tags(&deleted),
        Err(StoreError::TagExists("Trip".to_owned()))
    );
}

fn keywords(names: &[&str], paths: &[&str]) -> SidecarKeywords {
    let strings = |values: &[&str]| values.iter().map(|value| (*value).to_owned()).collect();
    SidecarKeywords {
        names: strings(names),
        paths: strings(paths),
    }
}

/// Each due item with the keywords it wants and those Glister added.
fn keywords_due(store: &LibraryStore) -> Vec<(MediaItemId, SidecarKeywords, SidecarKeywords)> {
    store
        .keywords_due()
        .expect("due")
        .into_iter()
        .map(|due| (due.id, due.wanted, due.added))
        .collect()
}

/// Records that each due item's sidecar holds the keywords it wants, all
/// added by Glister but `there` (written by another program).
fn write_keywords(store: &mut LibraryStore, there: &[&str]) {
    let written: Vec<_> = store
        .keywords_due()
        .expect("due")
        .into_iter()
        .map(|due| {
            let added = |values: &[String]| {
                values
                    .iter()
                    .filter(|value| !there.contains(&value.as_str()))
                    .cloned()
                    .collect()
            };
            KeywordsWritten {
                id: due.id,
                added: SidecarKeywords {
                    names: added(&due.wanted.names),
                    paths: added(&due.wanted.paths),
                },
                wanted: due.wanted,
            }
        })
        .collect();
    store.record_sidecar_keywords(&written).expect("recorded");
}

#[test]
fn tags_changed_in_glister_are_due_as_keywords_until_written() {
    let (mut store, ids) = library(3);
    let places = create(&mut store, "Places", None);
    let paris = store
        .create_tag(&tag("Paris", Some(places)), &ids[..3])
        .expect("Paris");
    from_shotwell(&store, places, "/Places", &[]);
    from_shotwell(&store, paris, "/Places/Paris", &ids[..3]);
    // Tags as Shotwell gave them are not written.
    assert_eq!(keywords_due(&store), []);

    let beach = store
        .create_tag(&tag("Beach", None), &ids[..1])
        .expect("Beach");

    // The changed item's sidecar mirrors all its tags.
    assert_eq!(
        keywords_due(&store),
        [(
            ids[0],
            keywords(&["Beach", "Paris"], &["Beach", "Places|Paris"]),
            SidecarKeywords::default()
        )]
    );
    // Its sidecar held `Paris` already.
    write_keywords(&mut store, &["Paris"]);
    assert_eq!(keywords_due(&store), []);

    // Removing a tag from Shotwell changes the item, but there is nothing
    // of Glister's to take out of its sidecar.
    store.remove_tag(paris, &ids[1..2]).expect("removed");
    assert_eq!(keywords_due(&store), []);

    // Undone: what Glister added for that tag comes back out, what was
    // there before stays, and the item's other tags stay mirrored.
    store.remove_tag(beach, &ids[..1]).expect("removed");
    assert_eq!(
        keywords_due(&store),
        [(
            ids[0],
            keywords(&["Paris"], &["Places|Paris"]),
            keywords(&["Beach"], &["Beach", "Places|Paris"])
        )]
    );
    write_keywords(&mut store, &["Paris"]);
    assert_eq!(keywords_due(&store), []);
    // The item nobody changed never was.
    assert!(
        store
            .keywords_due()
            .expect("due")
            .iter()
            .all(|due| due.id != ids[2])
    );
}

#[test]
fn renaming_or_deleting_a_tag_from_shotwell_mirrors_its_items_tags_from_then_on() {
    let (mut store, ids) = library(3);
    let places = create(&mut store, "Places", None);
    let paris = store
        .create_tag(&tag("Paris", Some(places)), &ids[..2])
        .expect("Paris");
    let beach = store
        .create_tag(&tag("Beach", None), &ids[..1])
        .expect("Beach");
    let other = store
        .create_tag(&tag("Other", None), &ids[2..])
        .expect("Other");
    from_shotwell(&store, places, "/Places", &[]);
    from_shotwell(&store, paris, "/Places/Paris", &ids[..2]);
    from_shotwell(&store, beach, "Beach", &ids[..1]);
    from_shotwell(&store, other, "Other", &ids[2..]);
    assert_eq!(keywords_due(&store), []);

    // Renamed: the paths change on every item under it, not on the others.
    store.rename_tag(places, "Cities").expect("renamed");
    let cities = [
        (
            ids[0],
            keywords(&["Beach", "Paris"], &["Beach", "Cities|Paris"]),
            SidecarKeywords::default(),
        ),
        (
            ids[1],
            keywords(&["Paris"], &["Cities|Paris"]),
            SidecarKeywords::default(),
        ),
    ];
    assert_eq!(keywords_due(&store), cities);
    write_keywords(&mut store, &[]);

    // Renamed back: the items keep mirroring their tags.
    store.rename_tag(places, "Places").expect("renamed back");
    assert_eq!(
        keywords_due(&store),
        [
            (
                ids[0],
                keywords(&["Beach", "Paris"], &["Beach", "Places|Paris"]),
                keywords(&["Beach", "Paris"], &["Beach", "Cities|Paris"])
            ),
            (
                ids[1],
                keywords(&["Paris"], &["Places|Paris"]),
                keywords(&["Paris"], &["Cities|Paris"])
            ),
        ]
    );
    write_keywords(&mut store, &[]);

    // Deleted: the item keeping another tag now has only that one; the
    // other has none left.
    let deleted = store.delete_tag(places).expect("deleted");
    assert_eq!(
        keywords_due(&store),
        [
            (
                ids[0],
                keywords(&["Beach"], &["Beach"]),
                keywords(&["Beach", "Paris"], &["Beach", "Places|Paris"])
            ),
            (
                ids[1],
                SidecarKeywords::default(),
                keywords(&["Paris"], &["Places|Paris"])
            ),
        ]
    );
    write_keywords(&mut store, &[]);

    store.restore_tags(&deleted).expect("restored");
    assert_eq!(
        keywords_due(&store),
        [
            (
                ids[0],
                keywords(&["Beach", "Paris"], &["Beach", "Places|Paris"]),
                keywords(&["Beach"], &["Beach"])
            ),
            (
                ids[1],
                keywords(&["Paris"], &["Places|Paris"]),
                SidecarKeywords::default()
            ),
        ]
    );
    write_keywords(&mut store, &[]);
    assert_eq!(keywords_due(&store), []);
}

#[test]
fn keywords_written_for_an_item_gone_or_changed_meanwhile_are_not_lost() {
    let (mut store, ids) = library(2);
    let trip = store.create_tag(&tag("Trip", None), &ids).expect("trip");
    let due = store.keywords_due().expect("due");
    assert_eq!(due.len(), 2);
    store.add_tag(trip, &ids).expect("nothing new");
    let other = create(&mut store, "Other", None);
    store.add_tag(other, &ids[..1]).expect("added");
    store.move_to_trash(&ids[1..], 1).expect("trash");
    store
        .delete_from_trash(&ids[1..], |_, _| true)
        .expect("deleted");

    let written: Vec<_> = due
        .into_iter()
        .map(|due| KeywordsWritten {
            id: due.id,
            added: due.wanted.clone(),
            wanted: due.wanted,
        })
        .collect();
    store.record_sidecar_keywords(&written).expect("recorded");

    // The item tagged since stays due; the one deleted left nothing.
    assert_eq!(
        keywords_due(&store),
        [(
            ids[0],
            keywords(&["Other", "Trip"], &["Other", "Trip"]),
            keywords(&["Trip"], &["Trip"])
        )]
    );
}

#[test]
fn an_item_claimed_for_a_write_never_recorded_is_due_again() {
    let (mut store, ids) = library(1);
    store.create_tag(&tag("Trip", None), &ids).expect("trip");
    write_keywords(&mut store, &[]);
    assert_eq!(keywords_due(&store), []);

    // A write claimed "Other", then Glister stopped: the sidecar may hold
    // it, though the item no longer wants it.
    store
        .claim_sidecar_keywords(ids[0], &keywords(&["Other"], &[]))
        .expect("claimed");

    assert_eq!(
        keywords_due(&store),
        [(
            ids[0],
            keywords(&["Trip"], &["Trip"]),
            keywords(&["Other", "Trip"], &["Trip"])
        )]
    );
    write_keywords(&mut store, &[]);
    assert_eq!(keywords_due(&store), []);
}

#[test]
fn the_keywords_of_several_items_come_in_one_call() {
    let (mut store, ids) = library(3);
    let places = create(&mut store, "Places", None);
    store
        .create_tag(&tag("Paris", Some(places)), &ids[..2])
        .expect("Paris");
    let people = create(&mut store, "People", None);
    // A name shared by two tags is one keyword, with two paths.
    store
        .create_tag(&tag("Paris", Some(people)), &ids[..1])
        .expect("a person");
    store
        .create_tag(&tag("Family", None), &ids[..1])
        .expect("Family");

    let keywords = store.tag_keywords(&ids).expect("keywords");

    assert_eq!(
        keywords.get(&ids[0]),
        Some(&SidecarKeywords {
            names: vec!["Family".to_owned(), "Paris".to_owned()],
            paths: vec![
                "Family".to_owned(),
                "People|Paris".to_owned(),
                "Places|Paris".to_owned()
            ],
        })
    );
    assert_eq!(
        keywords.get(&ids[1]),
        Some(&SidecarKeywords {
            names: vec!["Paris".to_owned()],
            paths: vec!["Places|Paris".to_owned()],
        })
    );
    assert_eq!(keywords.get(&ids[2]), None, "no tags");
}
