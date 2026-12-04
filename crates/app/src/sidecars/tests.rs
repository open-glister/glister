// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

use glister_domain::{
    CaptureFacts, CaptureTime, LocalDateTime, MediaItem, MediaKind, Orientation, PixelSize,
    RelativePath,
};
use glister_library_store::{
    CaptureTimeChange, CaptureTimeChanged, CaptureTimeState, FileFacts, LibraryStore,
};

use super::*;

/// Stands for a picture: the writer never reads it.
const PHOTO: &[u8] = b"\xFF\xD8\xFF\xE0 not really a picture \xFF\xD9";

fn photo(path: &str) -> MediaItem {
    MediaItem {
        kind: MediaKind::Photo,
        path: RelativePath::new(path).expect("path"),
        file_size: PHOTO.len() as u64,
        mime_type: "image/jpeg".to_owned(),
        captured: Some(CaptureTime {
            // 2012-03-12 12:00:00.
            local: LocalDateTime::from_seconds(1_331_553_600),
            utc_offset: None,
        }),
        imported_at_unix: 1_800_000_000,
        import_batch: 1_800_000_000,
        pixel_size: PixelSize::new(4000, 3000),
        orientation: Orientation::Normal,
        video_duration: None,
        favourite: false,
        trashed_at_unix: None,
        title: None,
        comment: None,
        event: None,
        facts: CaptureFacts::default(),
    }
}

/// A library of `count` pictures in `album`, every one set to 1990 in one
/// committed change, whose sidecars nothing wrote yet: as Glister left it
/// if it stopped at once.
struct Library {
    folder: tempfile::TempDir,
    paths: Vec<PathBuf>,
    /// What undoes the change to 1990.
    undo: Vec<CaptureTimeState>,
}

impl Library {
    fn new(count: usize) -> Self {
        let folder = tempfile::tempdir().expect("temporary folder");
        let root = folder.path().join("library");
        fs::create_dir_all(root.join("album")).expect("album");
        let items: Vec<_> = (0..count)
            .map(|index| photo(&format!("album/{index}.jpg")))
            .collect();
        let paths: Vec<_> = items.iter().map(|item| item.path.resolve(&root)).collect();
        for path in &paths {
            fs::write(path, PHOTO).expect("photo");
        }
        let mut store = LibraryStore::open(folder.path().join("library.db")).expect("store");
        store.set_library_root(&root).expect("root");
        let ids = store.insert_items(&items).expect("items");
        // The indexer read the pictures, which agree with the library.
        let read: Vec<_> = items
            .iter()
            .zip(&ids)
            .map(|(item, id)| {
                let facts = FileFacts {
                    captured: item.captured,
                    ..FileFacts::default()
                };
                (*id, facts)
            })
            .collect();
        store
            .record_file_facts(&read, &jiff::tz::TimeZone::UTC)
            .expect("read");
        let changed = store
            .change_capture_times(&ids, CaptureTimeChange::Year(1990))
            .expect("change");
        let undo = changed.iter().map(CaptureTimeChanged::before).collect();
        Self {
            folder,
            paths,
            undo,
        }
    }

    fn album(&self) -> PathBuf {
        self.folder.path().join("library/album")
    }

    /// The library as Glister opens it at its next start.
    fn open(&self) -> crate::library::Library {
        let (library, opened) =
            crate::library::Library::open(self.folder.path().join("library.db"), |_| Ok(()));
        opened
            .recv_blocking()
            .expect("opened")
            .expect("no open error");
        library
    }

    fn store(&self) -> LibraryStore {
        LibraryStore::open(self.folder.path().join("library.db")).expect("store")
    }

    fn due(&self) -> usize {
        self.store().sidecars_due().expect("due").len()
    }

    fn assert_pictures_untouched(&self) {
        for path in &self.paths {
            assert_eq!(fs::read(path).expect("picture"), PHOTO);
        }
    }
}

fn sidecar_path(path: &Path) -> PathBuf {
    glister_metadata_writer::sidecar_path(path)
}

fn sidecar(path: &Path) -> Option<String> {
    fs::read_to_string(sidecar_path(path)).ok()
}

#[test]
fn a_date_committed_before_glister_stopped_is_written_at_the_next_start() {
    let library = Library::new(1);
    assert_eq!(sidecar(&library.paths[0]), None);
    assert_eq!(library.due(), 1);

    let counts = write_due(&library.open(), &mut HashSet::new());

    assert_eq!(counts.written, 1);
    assert!(counts.not_written.is_empty(), "{counts:?}");
    let written = sidecar(&library.paths[0]).expect("sidecar");
    assert!(written.contains("exif:DateTimeOriginal=\"1990-03-12T12:00:00\""));
    assert!(written.contains("photoshop:DateCreated=\"1990-03-12T12:00:00\""));
    assert_eq!(library.due(), 0);
    library.assert_pictures_untouched();

    // Nothing is due any more: the next pass writes nothing.
    assert_eq!(
        write_due(&library.open(), &mut HashSet::new()),
        SidecarCounts::default()
    );
}

#[test]
fn a_failed_write_stays_due_but_waits_for_the_next_start() {
    let library = Library::new(1);
    fs::set_permissions(library.album(), fs::Permissions::from_mode(0o555)).expect("read-only");
    let opened = library.open();
    let mut given_up = HashSet::new();

    let counts = write_due(&opened, &mut given_up);
    let again = write_due(&opened, &mut given_up);

    fs::set_permissions(library.album(), fs::Permissions::from_mode(0o755)).expect("writable");
    assert_eq!(counts.written, 0);
    assert_eq!(counts.not_written.values().sum::<usize>(), 1, "{counts:?}");
    assert_eq!(again, SidecarCounts::default());
    assert_eq!(library.due(), 1);
    assert_eq!(sidecar(&library.paths[0]), None);
    library.assert_pictures_untouched();

    // The next start tries again.
    drop(opened);
    let counts = write_due(&library.open(), &mut HashSet::new());
    assert_eq!(counts.written, 1);
    assert_eq!(library.due(), 0);
}

#[test]
fn a_large_change_is_written_in_batches() {
    let library = Library::new(BATCH + 3);

    let counts = write_due(&library.open(), &mut HashSet::new());

    assert_eq!(counts.written, BATCH + 3);
    assert_eq!(library.due(), 0);
    assert!(
        library
            .paths
            .iter()
            .all(|path| sidecar(path).is_some_and(|text| text.contains("1990-03-12")))
    );
    library.assert_pictures_untouched();
}

#[test]
fn an_undone_date_comes_back_out_of_the_sidecars() {
    let library = Library::new(2);
    // One picture had a sidecar of another program's already.
    let foreign = "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n \
         <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n  \
         <rdf:Description rdf:about=\"\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\"\n   \
         xmp:Rating=\"4\"/>\n </rdf:RDF>\n</x:xmpmeta>\n";
    fs::write(sidecar_path(&library.paths[1]), foreign).expect("foreign sidecar");
    let opened = library.open();
    assert_eq!(write_due(&opened, &mut HashSet::new()).written, 2);
    assert!(sidecar(&library.paths[1]).is_some_and(|text| text.contains("1990-03-12")));

    // The change is undone: neither picture has an edited date any more.
    library
        .store()
        .restore_capture_times(&library.undo)
        .expect("undo");
    assert_eq!(library.due(), 2);
    let counts = write_due(&opened, &mut HashSet::new());

    assert_eq!(counts.written, 2, "{counts:?}");
    assert_eq!(library.due(), 0);
    // The sidecar Glister made is gone; the other keeps all it held, and
    // the namespaces Glister declared there.
    assert_eq!(sidecar(&library.paths[0]), None);
    let kept = sidecar(&library.paths[1]).expect("the other sidecar");
    assert!(!kept.contains("Date"), "{kept}");
    assert!(kept.contains("xmp:Rating=\"4\""), "{kept}");
    library.assert_pictures_untouched();
}
