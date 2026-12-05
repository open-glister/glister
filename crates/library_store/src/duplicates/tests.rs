// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Signatures, grouping and its rules, the user's choices, and removal:
//! only the items marked move, and never a kept one.

use glister_domain::{
    Album, CaptureFacts, CaptureTime, ContentHash, LocalDateTime, MediaItem, MediaKind,
    Orientation, PixelSize, RelativePath, Tag,
};

use super::*;

/// The threshold `glister_media` uses.
const MAX_CELL: u8 = 4;

/// 2026-11-28 00:00:00 UTC.
const NOW: i64 = 1_795_824_000;

/// A 4000 × 3000 photo of `file_size` bytes at `name.jpg`, imported at
/// second `imported`, undated.
fn photo(name: &str, file_size: u64, imported: i64) -> MediaItem {
    MediaItem {
        kind: MediaKind::Photo,
        path: RelativePath::new(format!("{name}.jpg")).expect("relative path"),
        file_size,
        mime_type: "image/jpeg".to_owned(),
        captured: None,
        imported_at_unix: imported,
        import_batch: imported,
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

/// `item`, `width` × `height` pixels.
fn sized(item: MediaItem, width: u32, height: u32) -> MediaItem {
    MediaItem {
        pixel_size: PixelSize::new(width, height),
        ..item
    }
}

/// `item`, captured at second `seconds` of the wall clock.
fn dated(item: MediaItem, seconds: i64) -> MediaItem {
    MediaItem {
        captured: Some(CaptureTime {
            local: LocalDateTime::from_seconds(seconds),
            utc_offset: None,
        }),
        ..item
    }
}

/// A picture's signature: cells varied by `picture`.
fn picture(picture: u8) -> PictureSignature {
    std::array::from_fn(|cell| {
        let cell = cell as u32;
        (20 + (cell * 7 + u32::from(picture) * 31 + (cell / 16) * u32::from(picture)) % 200) as u8
    })
}

/// `signature`, with `cells` of its cells changed by `by` levels.
fn changed(signature: PictureSignature, cells: usize, by: u8) -> PictureSignature {
    let mut signature = signature;
    for cell in signature.iter_mut().take(cells) {
        *cell = cell.saturating_add(by);
    }
    signature
}

/// A library holding `items`, ids 1 onwards, each with its signature.
fn library(items: &[(MediaItem, Option<PictureSignature>)]) -> LibraryStore {
    let mut store = LibraryStore::open_in_memory().expect("store");
    let media: Vec<MediaItem> = items.iter().map(|(item, _)| item.clone()).collect();
    let ids = store.insert_items(&media).expect("insert");
    let signatures: Vec<(MediaItemId, Option<PictureSignature>)> = ids
        .into_iter()
        .zip(items)
        .map(|(id, (_, signature))| (id, *signature))
        .collect();
    store.record_signatures(&signatures).expect("signatures");
    store
}

fn id(index: i64) -> MediaItemId {
    MediaItemId::new(index).expect("positive")
}

/// Each group's ids, the kept one first.
fn groups(store: &LibraryStore) -> Vec<Vec<i64>> {
    store
        .duplicate_groups(MAX_CELL, &HashSet::new())
        .expect("groups")
        .iter()
        .map(|group| group.items.iter().map(|(id, _)| id.get()).collect())
        .collect()
}

/// Every item in the Trash, by id.
fn trashed(store: &LibraryStore) -> Vec<i64> {
    let mut ids: Vec<i64> = store
        .trash()
        .expect("trash")
        .iter()
        .map(|entry| entry.id.get())
        .collect();
    ids.sort_unstable();
    ids
}

/// The removals the user's marks make of `groups`, as Duplicates sends
/// them: every item but the kept one.
fn marked(groups: &[DuplicateGroup]) -> Vec<DuplicateRemoval> {
    groups
        .iter()
        .map(|group| DuplicateRemoval {
            keep: group.keep(),
            remove: group.items[1..].iter().map(|(id, _)| *id).collect(),
        })
        .collect()
}

#[test]
fn every_photo_is_signed_once_and_videos_never() {
    let video = MediaItem {
        kind: MediaKind::Video,
        mime_type: "video/mp4".to_owned(),
        ..photo("clip", 10, 3)
    };
    let mut store = LibraryStore::open_in_memory().expect("store");
    store
        .insert_items(&[photo("a", 10, 1), photo("b", 10, 2), video])
        .expect("insert");
    let unsigned = |store: &LibraryStore| -> Vec<i64> {
        store
            .photos_without_signature()
            .expect("photos")
            .iter()
            .map(|file| file.id.get())
            .collect()
    };
    // Newest first.
    assert_eq!(unsigned(&store), [2, 1]);

    // One decoded, one that cannot be: neither is asked for again; an
    // item gone meanwhile is skipped.
    store
        .record_signatures(&[(id(1), Some(picture(1))), (id(2), None), (id(9), None)])
        .expect("record");
    assert!(unsigned(&store).is_empty());
    let rows: i64 = store
        .connection
        .query_row("SELECT COUNT(*) FROM picture_signatures", [], |row| {
            row.get(0)
        })
        .expect("count");
    assert_eq!(rows, 2);
}

#[test]
fn copies_group_under_the_one_best_kept() {
    let base = picture(1);
    let store = library(&[
        // 1: the original.
        (photo("original", 3_000_000, 10), Some(base)),
        // 2: a thumbnail of it, its cells a little off.
        (
            sized(photo("thumbnail", 9_000, 20), 160, 120),
            Some(changed(base, 40, MAX_CELL)),
        ),
        // 3: recompressed at full size: smaller.
        (
            photo("recompressed", 900_000, 30),
            Some(changed(base, 256, 2)),
        ),
        // 4: another picture.
        (photo("other", 3_000_000, 40), Some(picture(2))),
        // 5: the next frame of a burst: one cell moved further.
        (
            photo("burst", 3_000_000, 50),
            Some(changed(base, 1, MAX_CELL + 1)),
        ),
        // 6: a photo that could not be decoded.
        (photo("undecoded", 3_000_000, 60), None),
    ]);

    assert_eq!(groups(&store), [vec![1, 3, 2]]);
    let group = &store
        .duplicate_groups(MAX_CELL, &HashSet::new())
        .expect("groups")[0];
    assert_eq!(group.keep(), id(1));
    assert_eq!(
        group.items[2].1.path,
        RelativePath::new("thumbnail.jpg").expect("path")
    );
}

#[test]
fn the_rules_leave_crops_bursts_and_the_trash_apart() {
    let base = picture(3);
    let trashed_copy = MediaItem {
        trashed_at_unix: Some(NOW),
        ..photo("trashed", 10, 5)
    };
    let video = MediaItem {
        kind: MediaKind::Video,
        ..photo("video", 10, 6)
    };
    let store = library(&[
        (dated(photo("a", 100, 1), 1_000), Some(base)),
        // Cropped to 16:9: another shape.
        (sized(photo("cropped", 50, 2), 4000, 2250), Some(base)),
        // Taken 3 seconds later: a burst.
        (dated(photo("later", 50, 3), 1_003), Some(base)),
        (trashed_copy, Some(base)),
        (video, Some(base)),
    ]);
    assert!(groups(&store).is_empty());

    // Two seconds apart, undated, or a thumbnail whose sides were rounded
    // (0.8 % off): copies.
    let store = library(&[
        (dated(photo("a", 100, 1), 1_000), Some(base)),
        (dated(photo("b", 90, 2), 1_002), Some(base)),
        (photo("c", 80, 3), Some(base)),
        (sized(photo("d", 70, 4), 160, 121), Some(base)),
    ]);
    assert_eq!(groups(&store), [vec![1, 2, 3, 4]]);
}

#[test]
fn an_undated_thumbnail_matches_at_twice_the_threshold() {
    let base = picture(3);
    let rough = changed(base, 10, 8);
    let store = library(&[
        (dated(photo("a", 100, 1), 1_000), Some(base)),
        // A quarter of the pixels, undated: a thumbnail.
        (sized(photo("thumbnail", 10, 2), 2000, 1500), Some(rough)),
    ]);
    assert_eq!(groups(&store), [vec![1, 2]]);

    // Rougher still; dated, maybe a burst's frame; more than a quarter of
    // the pixels: not copies.
    for (copy, signature) in [
        (
            sized(photo("rougher", 10, 2), 2000, 1500),
            changed(base, 10, 9),
        ),
        (
            dated(sized(photo("dated", 10, 2), 2000, 1500), 1_001),
            rough,
        ),
        (sized(photo("larger", 10, 2), 2400, 1800), rough),
    ] {
        let store = library(&[
            (dated(photo("a", 100, 1), 1_000), Some(base)),
            (copy, Some(signature)),
        ]);
        assert!(groups(&store).is_empty());
    }
}

#[test]
fn the_same_bytes_are_copies_whatever_their_signatures() {
    let mut store = library(&[
        (photo("a", 100, 1), None),
        (photo("b", 100, 2), Some(picture(4))),
        (photo("c", 100, 3), Some(picture(5))),
    ]);
    store
        .record_content_hashes(&[
            (id(1), ContentHash([7; 32])),
            (id(2), ContentHash([7; 32])),
            (id(3), ContentHash([8; 32])),
        ])
        .expect("hashes");

    assert_eq!(groups(&store), [vec![1, 2]]);
}

#[test]
fn the_item_kept_has_the_most_pixels_then_the_largest_file_a_date_and_the_oldest_import() {
    let base = picture(6);
    // Each pair: the first is kept.
    let pairs = [
        (
            sized(photo("big", 10, 9), 4000, 3000),
            sized(photo("small", 99, 1), 400, 300),
        ),
        (photo("large", 99, 9), photo("light", 10, 1)),
        (dated(photo("dated", 10, 9), 500), photo("undated", 10, 1)),
        (photo("older", 10, 1), photo("newer", 10, 9)),
    ];
    for (kept, other) in pairs {
        let name = kept.path.as_path().display().to_string();
        let store = library(&[(other, Some(base)), (kept, Some(base))]);
        assert_eq!(groups(&store), [vec![2, 1]], "{name}");
    }
}

#[test]
fn a_copy_is_grouped_with_the_one_it_copies_never_through_another_copy() {
    let base = picture(7);
    // 2 copies 1, 3 copies 2 but not 1: 3 is not marked for 1.
    let store = library(&[
        (photo("a", 300, 1), Some(base)),
        (photo("b", 200, 2), Some(changed(base, 256, 3))),
        (photo("c", 100, 3), Some(changed(base, 256, 6))),
    ]);
    assert_eq!(groups(&store), [vec![1, 2]]);
}

#[test]
fn the_kept_item_chosen_stays_chosen() {
    let base = picture(8);
    let mut store = library(&[
        (photo("a", 300, 1), Some(base)),
        (photo("b", 200, 2), Some(base)),
        (photo("c", 100, 3), Some(base)),
    ]);
    assert_eq!(groups(&store), [vec![1, 2, 3]]);

    store
        .keep_duplicate(&[id(1), id(2), id(3)], id(3))
        .expect("keep");
    assert_eq!(groups(&store), [vec![3, 1, 2]]);
    // Chosen again: only the last choice counts.
    store
        .keep_duplicate(&[id(3), id(1), id(2)], id(2))
        .expect("keep");
    assert_eq!(groups(&store), [vec![2, 1, 3]]);

    // A copy kept in another group is never marked for removal here.
    store.keep_duplicate(&[id(3)], id(3)).expect("keep");
    assert_eq!(groups(&store), [vec![2, 1]]);
}

#[test]
fn not_duplicates_stays_so_even_when_a_copy_of_one_arrives() {
    let base = picture(9);
    let mut store = library(&[
        (photo("a", 300, 1), Some(base)),
        (photo("b", 200, 2), Some(changed(base, 10, 3))),
    ]);
    store.dismiss_duplicates(&[id(1), id(2)]).expect("dismiss");
    assert!(groups(&store).is_empty());

    // A larger copy of both: it gathers one, never both again.
    store.insert_items(&[photo("c", 900, 3)]).expect("insert");
    store
        .record_signatures(&[(id(3), Some(base))])
        .expect("signature");
    assert_eq!(groups(&store), [vec![3, 1]]);
}

#[test]
fn a_copy_turned_otherwise_than_its_picture_is_a_copy() {
    let base = picture(10);
    let store = library(&[
        (photo("upright", 300, 1), Some(base)),
        // Its pixels turned a quarter turn left: portrait.
        (
            sized(photo("turned", 200, 2), 3000, 4000),
            Some(turned(&base, 3)),
        ),
        // Turned half a turn, in a landscape file.
        (photo("upside-down", 100, 3), Some(turned(&base, 2))),
        // Another picture, turned.
        (
            sized(photo("other", 400, 4), 3000, 4000),
            Some(turned(&picture(11), 1)),
        ),
    ]);
    assert_eq!(groups(&store), [vec![1, 2, 3]]);
}

/// The orientation and orientation mark of item `index`.
fn orientation(store: &LibraryStore, index: i64) -> (Orientation, bool) {
    store
        .connection
        .query_row(
            "SELECT orientation, edited & ?2 <> 0 FROM media_items WHERE id = ?1",
            params![index, EditedFacts::ORIENTATION.bits()],
            |row| Ok((orientation_from_db(row, 0)?, row.get(1)?)),
        )
        .expect("orientation")
}

#[test]
fn the_kept_item_shows_as_the_copy_the_user_rotated() {
    let base = picture(10);
    // Each file says Normal.
    let files = |_: &RelativePath| Some(Orientation::Normal);
    let remove = |store: &mut LibraryStore, keep: i64, copies: &[i64]| {
        store
            .remove_duplicates(
                &[DuplicateRemoval {
                    keep: id(keep),
                    remove: copies.iter().copied().map(id).collect(),
                }],
                NOW,
                &files,
            )
            .expect("remove")
    };

    // The copy rotated right: the kept one turns right too.
    let mut store = library(&[
        (photo("kept", 300, 1), Some(base)),
        (sized(photo("copy", 200, 2), 2000, 1500), Some(base)),
    ]);
    store
        .rotate(&[id(2)], QuarterTurn::Clockwise, &[])
        .expect("rotate");
    store
        .connection
        .execute("UPDATE media_items SET sidecar_mirror = 0", [])
        .expect("untouched");
    let removed = remove(&mut store, 1, &[2]);
    assert_eq!(orientation(&store, 1), (Orientation::Rotate90, true));
    assert_eq!(removed.turned.len(), 1);
    let mirrored: bool = store
        .connection
        .query_row(
            "SELECT sidecar_mirror FROM media_items WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .expect("mirror");
    assert!(mirrored, "its sidecar mirrors its orientation");

    // A copy whose file is turned left, rotated right to show upright,
    // shows as the kept one already does: nothing turns.
    let mut store = library(&[
        (photo("kept", 300, 1), Some(base)),
        (
            sized(photo("copy", 200, 2), 1500, 2000),
            Some(turned(&base, 3)),
        ),
    ]);
    store
        .rotate(&[id(2)], QuarterTurn::Clockwise, &[])
        .expect("rotate");
    assert!(remove(&mut store, 1, &[2]).turned.is_empty());
    assert_eq!(orientation(&store, 1), (Orientation::Normal, false));

    // The kept item rotated itself keeps its own rotation.
    let mut store = library(&[
        (photo("kept", 300, 1), Some(base)),
        (sized(photo("copy", 200, 2), 2000, 1500), Some(base)),
    ]);
    store
        .rotate(&[id(1)], QuarterTurn::CounterClockwise, &[])
        .expect("rotate");
    store
        .rotate(&[id(2)], QuarterTurn::Clockwise, &[])
        .expect("rotate");
    assert!(remove(&mut store, 1, &[2]).turned.is_empty());
    assert_eq!(orientation(&store, 1), (Orientation::Rotate270, true));
}

#[test]
fn removing_merges_albums_tags_and_the_favourite_into_the_kept_item() {
    let base = picture(10);
    let favourite = MediaItem {
        favourite: true,
        hidden: true,
        ..photo("b", 200, 2)
    };
    let mut store = library(&[
        (photo("a", 300, 1), Some(base)),
        (favourite, Some(base)),
        (photo("c", 100, 3), Some(base)),
    ]);
    let tag = |name: &str| Tag {
        name: name.to_owned(),
        parent: None,
    };
    let shared = store
        .create_tag(&tag("Shared"), &[id(1), id(2)])
        .expect("tag");
    let copied = store.create_tag(&tag("Copied"), &[id(3)]).expect("tag");
    let album = |name: &str| Album {
        name: name.to_owned(),
        query: None,
    };
    let trip = store.create_album(&album("Trip"), &[id(2)]).expect("album");
    let mine = store.create_album(&album("Mine"), &[id(1)]).expect("album");

    let groups = store
        .duplicate_groups(MAX_CELL, &HashSet::new())
        .expect("groups");
    // As imported: no item changed in Glister yet.
    store
        .connection
        .execute("UPDATE media_items SET sidecar_mirror = 0", [])
        .expect("untouched");
    let mut removed = store
        .remove_duplicates(&marked(&groups), NOW, &|_| None)
        .expect("remove");
    removed.moved.sort_unstable();
    // The kept item's tags changed: its sidecar mirrors them.
    let mirrored: Vec<(i64, bool)> = store
        .connection
        .prepare("SELECT id, sidecar_mirror FROM media_items ORDER BY id")
        .expect("prepare")
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .expect("query")
        .collect::<rusqlite::Result<_>>()
        .expect("rows");
    assert_eq!(mirrored, [(1, true), (2, false), (3, false)]);

    assert_eq!(
        removed,
        RemovedDuplicates {
            moved: vec![id(2), id(3)],
            favourites: vec![id(1)],
            tagged: vec![id(1)],
            in_albums: vec![id(1)],
            turned: Vec::new(),
            faces: Vec::new(),
            skipped: 0,
        }
    );
    assert_eq!(trashed(&store), [2, 3]);
    let kept = store.item(id(1)).expect("item").expect("kept");
    assert!(kept.favourite && kept.trashed_at_unix.is_none() && !kept.hidden);
    assert_eq!(store.tag_items(shared).expect("tag"), [id(1)]);
    assert_eq!(store.tag_items(copied).expect("tag"), [id(1)]);
    assert_eq!(store.album_items(trip).expect("album"), [id(1)]);
    assert_eq!(store.album_items(mine).expect("album"), [id(1)]);
    // Restored, the copies come back with what they had.
    store.restore_from_trash(&[id(2), id(3)]).expect("restore");
    let mut tagged = store.tag_items(copied).expect("tag");
    tagged.sort_unstable();
    assert_eq!(tagged, [id(1), id(3)]);
}

#[test]
fn only_the_items_marked_move_and_never_one_kept() {
    let (first, second, third) = (picture(11), picture(12), picture(13));
    let mut store = library(&[
        // Group 1: 1 kept, 2 and 3 marked.
        (photo("1", 300, 1), Some(first)),
        (photo("2", 200, 2), Some(first)),
        (photo("3", 100, 3), Some(first)),
        // Group 2: 4 kept, 5 marked.
        (photo("4", 300, 4), Some(second)),
        (photo("5", 200, 5), Some(second)),
        // Group 3: 6 kept, 7 marked.
        (photo("6", 300, 6), Some(third)),
        (photo("7", 200, 7), Some(third)),
        // Not a copy of anything.
        (photo("8", 300, 8), Some(picture(14))),
    ]);
    let all = |store: &LibraryStore| -> Vec<i64> {
        let mut ids: Vec<i64> = store
            .timeline()
            .expect("timeline")
            .iter()
            .map(|entry| entry.id.get())
            .collect();
        ids.sort_unstable();
        ids
    };
    let shown = store
        .duplicate_groups(MAX_CELL, &HashSet::new())
        .expect("groups");
    assert_eq!(groups(&store), [vec![6, 7], vec![4, 5], vec![1, 2, 3]]);

    // The user keeps 3 in group 1 instead; meanwhile a rescan changed
    // 5's signature (it no longer matches 4) and a new copy of 6 arrived.
    store
        .keep_duplicate(&[id(1), id(2), id(3)], id(3))
        .expect("keep");
    let mut marks = marked(&shown);
    marks[2] = DuplicateRemoval {
        keep: id(3),
        remove: vec![id(1), id(2)],
    };
    store
        .record_signatures(&[(id(5), Some(picture(15)))])
        .expect("rescan");
    store.insert_items(&[photo("9", 100, 9)]).expect("insert");
    store
        .record_signatures(&[(id(9), Some(third))])
        .expect("signature");
    // And the user kept group 2 whole after all: no mark there.
    marks[1].remove.clear();

    let removed = store
        .remove_duplicates(&marks, NOW, &|_| None)
        .expect("remove");

    // Exactly what was marked when the user confirmed.
    let mut moved: Vec<i64> = removed.moved.iter().map(|id| id.get()).collect();
    moved.sort_unstable();
    assert_eq!(moved, [1, 2, 7]);
    assert_eq!(trashed(&store), [1, 2, 7]);
    assert_eq!(all(&store), [3, 4, 5, 6, 8, 9]);

    // Asked again, nothing more moves: those in the Trash keep their date.
    let again = store
        .remove_duplicates(&marks, NOW + 60, &|_| None)
        .expect("again");
    assert!(again.moved.is_empty());
    let dates: Vec<Option<i64>> = [1, 2, 7]
        .into_iter()
        .map(|index| {
            store
                .item(id(index))
                .expect("item")
                .expect("there")
                .trashed_at_unix
        })
        .collect();
    assert_eq!(dates, [Some(NOW); 3]);
}

#[test]
fn a_request_naming_a_kept_item_to_remove_moves_nothing() {
    let base = picture(16);
    let mut store = library(&[
        (photo("a", 300, 1), Some(base)),
        (photo("b", 200, 2), Some(base)),
        (photo("c", 300, 3), Some(picture(17))),
        (photo("d", 200, 4), Some(picture(17))),
    ]);
    // Kept in its own group, then in another's.
    for removals in [
        vec![DuplicateRemoval {
            keep: id(1),
            remove: vec![id(2), id(1)],
        }],
        vec![
            DuplicateRemoval {
                keep: id(1),
                remove: vec![id(2)],
            },
            DuplicateRemoval {
                keep: id(3),
                remove: vec![id(4), id(1)],
            },
        ],
    ] {
        assert_eq!(
            store.remove_duplicates(&removals, NOW, &|_| None),
            Err(StoreError::KeptAndRemoved(1))
        );
        assert!(trashed(&store).is_empty());
    }
}

#[test]
fn a_group_whose_kept_item_left_meanwhile_stays_whole() {
    let base = picture(18);
    let mut store = library(&[
        (photo("a", 300, 1), Some(base)),
        (photo("b", 200, 2), Some(base)),
        (photo("c", 300, 3), Some(picture(19))),
        (photo("d", 200, 4), Some(picture(19))),
    ]);
    let marks = marked(
        &store
            .duplicate_groups(MAX_CELL, &HashSet::new())
            .expect("groups"),
    );
    // The kept 1 goes to the Trash from another view before the move.
    store.move_to_trash(&[id(1)], NOW - 10).expect("trash");

    let removed = store
        .remove_duplicates(&marks, NOW, &|_| None)
        .expect("remove");

    assert_eq!(removed.moved, [id(4)]);
    assert_eq!(removed.skipped, 1);
    assert_eq!(trashed(&store), [1, 4]);
}

#[test]
fn a_deleted_item_takes_its_choices_with_it() {
    let base = picture(20);
    let mut store = library(&[
        (photo("a", 300, 1), Some(base)),
        (photo("b", 200, 2), Some(base)),
    ]);
    store.keep_duplicate(&[id(1), id(2)], id(2)).expect("keep");
    store.dismiss_duplicates(&[id(1), id(2)]).expect("dismiss");
    store.move_to_trash(&[id(1)], NOW).expect("trash");
    store
        .delete_from_trash(&[id(1)], |_, _| true)
        .expect("delete");

    let left: (i64, i64, i64) = store
        .connection
        .query_row(
            "SELECT (SELECT COUNT(*) FROM picture_signatures), \
                    (SELECT COUNT(*) FROM duplicate_keepers), \
                    (SELECT COUNT(*) FROM duplicate_dismissals)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .expect("counts");
    assert_eq!(left, (1, 1, 0));
}

#[test]
fn bins_reach_every_copy_and_no_more_than_one_neighbour() {
    let (reach, width) = (4.0, 8.0);
    for value in 0..=255 {
        let value = value as f32 + 0.5;
        let (bin, neighbour) = bins(value, width, reach);
        for delta in [-reach, -1.0, 0.0, 1.0, reach] {
            let (other, _) = bins((value + delta).max(0.0), width, reach);
            assert!(other == bin || Some(other) == neighbour, "{value} {delta}");
        }
    }
}

#[test]
fn twenty_thousand_photos_are_grouped_without_comparing_every_pair() {
    // 20,000 pictures, each quarter of its grid at its own brightness, and
    // 500 thumbnails of some of them: each is found under its picture.
    let signature = |picture: u32| -> PictureSignature {
        let mut random = u64::from(picture).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut next = move || {
            random ^= random << 13;
            random ^= random >> 7;
            random ^= random << 17;
            random
        };
        let quarters: [u64; 4] = std::array::from_fn(|_| 30 + next() % 196);
        std::array::from_fn(|cell| {
            let quarter = usize::from(cell / 16 >= 8) * 2 + usize::from(cell % 16 >= 8);
            (quarters[quarter] + next() % 30).min(255) as u8
        })
    };
    let photos: Vec<Photo> = (0..20_500_u32)
        .map(|index| {
            let original = index < 20_000;
            Photo {
                id: id(i64::from(index) + 1),
                signature: Some(signature(if original {
                    index
                } else {
                    (index - 20_000) * 37
                })),
                content_hash: None,
                shape: Some(1.5),
                pixels: if original { 12_000_000 } else { 19_200 },
                file_size: 1,
                captured: None,
                imported: 0,
                kept: false,
            }
        })
        .collect();

    let started = std::time::Instant::now();
    let groups = group(&photos, &HashSet::new(), MAX_CELL);
    eprintln!("20,500 photos grouped in {:?}", started.elapsed());

    assert_eq!(groups.len(), 500);
    for members in &groups {
        assert_eq!(members.len(), 2);
        assert_eq!(members[0], (members[1] - 20_000) * 37);
    }
}

#[test]
fn a_photo_whose_file_is_missing_is_never_kept() {
    // The first file went; the same picture was imported again as the
    // second, and a smaller copy as the third.
    let store = library(&[
        (photo("gone", 300, 1), Some(picture(1))),
        (photo("again", 300, 2), Some(picture(1))),
        (sized(photo("small", 20, 3), 160, 120), Some(picture(1))),
    ]);
    let missing = HashSet::from([id(1)]);
    let shown: Vec<Vec<i64>> = store
        .duplicate_groups(MAX_CELL, &missing)
        .expect("groups")
        .iter()
        .map(|group| group.items.iter().map(|(id, _)| id.get()).collect())
        .collect();
    assert_eq!(shown, [vec![2, 3]]);
    // Without its copy, the photo left alone is in no group.
    let missing = HashSet::from([id(1), id(3)]);
    assert!(
        store
            .duplicate_groups(MAX_CELL, &missing)
            .expect("groups")
            .is_empty()
    );
}

#[test]
fn copies_holding_what_the_merge_leaves_are_told_apart() {
    let store = library(&[
        (photo("a", 100, 1), Some(picture(1))),
        (photo("faces", 100, 2), Some(picture(1))),
        (photo("titled", 100, 3), Some(picture(1))),
        (photo("dated", 100, 4), Some(picture(1))),
        (photo("plain", 100, 5), Some(picture(1))),
    ]);
    store
        .connection
        .execute_batch(
            "INSERT INTO persons (id, name) VALUES (1, 'Ada');
             INSERT INTO faces (id, item_id, x, y, width, height, origin, status, person_id, \
                assigned_by) VALUES (1, 2, 0.1, 0.1, 0.2, 0.2, 0, 0, 1, 1), \
                (2, 5, 0.1, 0.1, 0.2, 0.2, 0, 0, 1, 0);
             UPDATE media_items SET title = 'Beach' WHERE id = 3;
             UPDATE media_items SET edited = 1 WHERE id = 4;",
        )
        .expect("user data");

    let unmerged = store
        .unmerged(&[id(1), id(2), id(3), id(4), id(5)])
        .expect("unmerged");
    // Named faces move to the kept photo.
    assert_eq!(
        unmerged,
        HashMap::from([
            (id(3), Unmerged::TitleOrComment),
            (id(4), Unmerged::EditedDateOrPlace),
        ])
    );
}

#[test]
fn the_faces_named_in_a_copy_move_to_the_kept_item_turned_as_it_shows() {
    let base = picture(10);
    // The copy's pixels are the kept one's turned a quarter turn left.
    let mut store = library(&[
        (photo("kept", 300, 1), Some(base)),
        (
            sized(photo("copy", 200, 2), 3000, 4000),
            Some(turned(&base, 3)),
        ),
    ]);
    // Face 1, named, and face 2, the machine's, in the copy; face 3, the
    // machine's, the same face as 1 in the kept photo.
    store
        .connection
        .execute_batch(
            "INSERT INTO persons (id, name, main_face_id) VALUES (1, 'Ada', NULL);
             INSERT INTO faces (id, item_id, x, y, width, height, origin, status, person_id, \
                assigned_by) VALUES (1, 2, 0.1, 0.2, 0.3, 0.1, 0, 0, 1, 1), \
                (2, 2, 0.5, 0.5, 0.1, 0.1, 0, 0, NULL, NULL), \
                (3, 1, 0.7, 0.1, 0.1, 0.3, 0, 0, 1, 0);
             UPDATE persons SET main_face_id = 1;
             UPDATE face_index SET next_face_id = 4;
             INSERT INTO face_scans (item_id, embedder) VALUES (1, 'model'), (2, 'model');",
        )
        .expect("faces");
    let removed = store
        .remove_duplicates(
            &[DuplicateRemoval {
                keep: id(1),
                remove: vec![id(2)],
            }],
            NOW,
            &|_| Some(Orientation::Normal),
        )
        .expect("remove");
    assert_eq!(removed.faces, [id(1)]);

    // Face, photo and assigned_by of each face left, by id.
    let faces: Vec<[Option<i64>; 3]> = store
        .connection
        .prepare("SELECT id, item_id, assigned_by FROM faces ORDER BY id")
        .expect("query")
        .query_map([], |row| Ok([row.get(0)?, row.get(1)?, row.get(2)?]))
        .expect("faces")
        .collect::<rusqlite::Result<_>>()
        .expect("faces");
    assert_eq!(
        faces,
        [[Some(1), Some(1), Some(1)], [Some(2), Some(2), None]],
        "the named face moved, the machine's stays, the kept photo's own face of Ada went"
    );
    let bounds: [f64; 4] = store
        .connection
        .query_row(
            "SELECT x, y, width, height FROM faces WHERE id = 1",
            [],
            |row| Ok([row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?]),
        )
        .expect("bounds");
    for (got, want) in bounds.iter().zip([0.7, 0.1, 0.1, 0.3]) {
        assert!((got - want).abs() < 1e-6, "{bounds:?}");
    }
    let main: Option<i64> = store
        .connection
        .query_row("SELECT main_face_id FROM persons", [], |row| row.get(0))
        .expect("person");
    assert_eq!(main, Some(1));
    // The copy, restored, is scanned again for the face it gave away.
    let scanned: Vec<i64> = store
        .connection
        .prepare("SELECT item_id FROM face_scans ORDER BY item_id")
        .expect("query")
        .query_map([], |row| row.get(0))
        .expect("scans")
        .collect::<rusqlite::Result<_>>()
        .expect("scans");
    assert_eq!(scanned, [1]);
}

#[test]
fn a_relinked_photo_is_signed_again() {
    let mut store = library(&[
        (photo("a", 100, 1), Some(picture(1))),
        (photo("b", 100, 2), Some(picture(1))),
    ]);
    assert!(
        store
            .photos_without_signature()
            .expect("unsigned")
            .is_empty()
    );

    let moved = store
        .relink(&[(id(1), RelativePath::new("moved/a.jpg").expect("path"))])
        .expect("relink");

    assert_eq!(moved, [id(1)]);
    let unsigned: Vec<MediaItemId> = store
        .photos_without_signature()
        .expect("unsigned")
        .iter()
        .map(|file| file.id)
        .collect();
    assert_eq!(unsigned, [id(1)]);
    assert!(groups(&store).is_empty());
}
