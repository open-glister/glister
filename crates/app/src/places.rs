// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Place names (`docs/places.md`): the place index, read once, and the
//! `Namer`, which names the located items' places in the background. A
//! place set by hand is named at once (`name_now`). Also what the map
//! draws (`atlas`), read from the file beside the index.
//!
//! The index is a file, `/usr/share/glister/places.bin` beside the face
//! models unless `--places` names another. Without it, places are simply
//! absent: one line says so, and the places already named stay. Nothing
//! here touches the network, and nothing logged names a place.

use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

use glister_library_store::{LibraryStore, StoreResult};
use glister_places::{
    Places,
    map::{Names, Outlines},
};
use glister_ui_gtk::source::Atlas;
use sha2::{Digest, Sha256};

use crate::library::{Library, Rerun};

/// Where the packaged place index lives, beside the face models
/// ([`crate::people::DEFAULT_MODELS`]).
pub const DEFAULT_PLACES: &str = "/usr/share/glister/places.bin";

/// Items named per library job: a few milliseconds of the library thread.
const BATCH: usize = 500;

/// The place index at `path`, with the SHA-256 of its file, which tells a
/// new index from the one the library's places came from. `None`, said in
/// one line, when it cannot be read.
pub(crate) fn load(path: &Path) -> Option<(Arc<Places>, String)> {
    let started = Instant::now();
    let loaded = std::fs::read(path).and_then(|bytes| {
        let places = Places::from_bytes(&bytes)?;
        let digest: String = Sha256::digest(&bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        Ok((Arc::new(places), digest))
    });
    match loaded {
        Ok(loaded) => {
            glister_profiler::profile!(
                "places: {} places loaded in {:.1}ms",
                loaded.0.len(),
                started.elapsed().as_secs_f64() * 1000.0
            );
            Some(loaded)
        }
        Err(error) => {
            eprintln!("glister: no place names: {}: {error}", path.display());
            None
        }
    }
}

/// Where the map's file is: beside the place index, under the name
/// `map.bin` (`/usr/share/glister/map.bin`).
pub(crate) fn map_beside(index: &Path) -> std::path::PathBuf {
    index.with_file_name("map.bin")
}

/// What the map draws (`docs/places.md`): the outlines of the file at
/// `map`, and the towns of `index` with the names of areas, each with the
/// zoom it shows from. Either is absent without its file, said in one
/// line for the map's.
pub(crate) fn atlas(map: &Path, index: Option<Arc<Places>>) -> Atlas {
    let started = Instant::now();
    let outlines = match Outlines::load(map) {
        Ok(outlines) => {
            glister_profiler::profile!(
                "map: outlines read in {:.1}ms",
                started.elapsed().as_secs_f64() * 1000.0
            );
            Some(Arc::new(outlines))
        }
        Err(error) => {
            eprintln!("glister: no map: {}: {error}", map.display());
            None
        }
    };
    let started = Instant::now();
    let labels = outlines
        .as_ref()
        .map_or(&[][..], |outlines| outlines.labels());
    let names = index.map(|index| Arc::new(Names::new(index, labels)));
    if let Some(names) = &names {
        glister_profiler::profile!(
            "map: {} towns and {} names of areas given their zooms in {:.1}ms",
            names.places().len(),
            labels.len(),
            started.elapsed().as_secs_f64() * 1000.0
        );
    }
    Atlas { outlines, names }
}

/// Names the places of the located items not named yet, a batch per
/// library job, until none is left or `stop` is set. Returns how many it
/// named.
pub(crate) fn name_unnamed(library: &Library, stop: &AtomicBool) -> usize {
    let started = Instant::now();
    let mut named = 0;
    while !stop.load(Ordering::Relaxed) {
        let batch = library.run(|opened| opened.store.name_places(BATCH));
        match batch.recv_blocking() {
            Ok(Ok(count)) => {
                named += count;
                if count < BATCH {
                    break;
                }
            }
            Ok(Err(error)) => {
                eprintln!("glister: cannot name the items' places: {error}");
                break;
            }
            // The library did not open.
            Err(_) => break,
        }
    }
    if named > 0 {
        glister_profiler::profile!(
            "places: {named} items named in {:.0}ms",
            started.elapsed().as_secs_f64() * 1000.0
        );
    }
    named
}

/// Names every located item not named yet on the library's own thread,
/// within the job that just set some items' place by hand: whoever asked
/// reads their places next. The same naming, batch by batch; anything the
/// [`Namer`] had left to name is named with them.
pub(crate) fn name_now(store: &mut LibraryStore) -> StoreResult<()> {
    while store.name_places(BATCH)? == BATCH {}
    Ok(())
}

/// Names the located items' places on a thread of its own: once the index
/// is read, then after each import. One runs at a time: asked while it
/// runs, it looks again once done.
#[derive(Clone, Default)]
pub(crate) struct Namer {
    rerun: Rerun,
    stop: Arc<AtomicBool>,
}

impl Namer {
    pub(crate) fn request(&self, library: &Library) {
        let (library, stop) = (library.clone(), Arc::clone(&self.stop));
        self.rerun.request("glister-places", move || {
            name_unnamed(&library, &stop);
        });
    }

    /// Names nothing more after the batch under way: the rest waits for
    /// the next start.
    pub(crate) fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use glister_domain::{
        CaptureFacts, GeoPoint, MediaItem, MediaItemId, MediaKind, Orientation, RelativePath,
    };
    use glister_places::{Entry, build_index};

    use super::*;

    fn located(index: usize) -> MediaItem {
        MediaItem {
            kind: MediaKind::Photo,
            path: RelativePath::new(format!("{index}.jpg")).expect("path"),
            file_size: 1_000,
            mime_type: "image/jpeg".to_owned(),
            captured: None,
            imported_at_unix: 1_700_000_000,
            import_batch: 1_700_000_000,
            pixel_size: None,
            orientation: Orientation::Normal,
            video_duration: None,
            favourite: false,
            hidden: false,
            trashed_at_unix: None,
            title: None,
            comment: None,
            event: None,
            facts: CaptureFacts {
                location: GeoPoint::new(48.86, 2.35),
                ..CaptureFacts::default()
            },
        }
    }

    /// A one-place index, written to `folder`.
    fn index_file(folder: &Path) -> std::path::PathBuf {
        let path = folder.join("places.bin");
        let bytes = build_index(&[Entry {
            latitude: 48.8566,
            longitude: 2.3522,
            name: "Paris".to_owned(),
            region: Some("Île-de-France".to_owned()),
            country: "France".to_owned(),
            population: 2_100_000,
        }]);
        std::fs::write(&path, bytes).expect("written");
        path
    }

    /// A library of `count` items in Paris, and their ids.
    fn library(folder: &Path, count: usize) -> (Library, Vec<MediaItemId>) {
        let (library, opened) = Library::open(folder.join("library.db"), move |opened| {
            let items: Vec<MediaItem> = (0..count).map(located).collect();
            opened
                .store
                .insert_items(&items)
                .map_err(|error| error.to_string())
        });
        let ids = opened.recv_blocking().expect("opened").expect("inserted");
        (library, ids)
    }

    fn place_of(library: &Library, id: MediaItemId) -> Option<String> {
        library
            .run(move |opened| opened.store.item_place(id))
            .recv_blocking()
            .expect("run")
            .expect("read")
    }

    #[test]
    fn a_missing_index_names_nothing_and_crashes_nothing() {
        let folder = tempfile::tempdir().expect("folder");
        assert!(load(&folder.path().join("places.bin")).is_none());
        std::fs::write(folder.path().join("broken.bin"), b"not an index").expect("written");
        assert!(load(&folder.path().join("broken.bin")).is_none());

        let (library, ids) = library(folder.path(), 3);
        assert_eq!(name_unnamed(&library, &AtomicBool::new(false)), 0);
        assert_eq!(place_of(&library, ids[0]), None);
    }

    #[test]
    fn the_namer_names_every_located_item_from_the_index_file() {
        let folder = tempfile::tempdir().expect("folder");
        let (places, index) = load(&index_file(folder.path())).expect("loaded");
        assert_eq!(index.len(), 64, "a SHA-256, in hexadecimal");
        let count = BATCH * 2 + 1;
        let (library, ids) = library(folder.path(), count);
        library
            .run(move |opened| opened.store.set_places(places, &index))
            .recv_blocking()
            .expect("run")
            .expect("set");

        assert_eq!(name_unnamed(&library, &AtomicBool::new(false)), count);
        for id in [ids[0], ids[count - 1]] {
            assert_eq!(
                place_of(&library, id).as_deref(),
                Some("Paris, Île-de-France, France")
            );
        }
    }

    #[test]
    fn a_stopped_namer_leaves_the_rest_for_its_next_run() {
        let folder = tempfile::tempdir().expect("folder");
        let (places, index) = load(&index_file(folder.path())).expect("loaded");
        let count = BATCH * 3;
        let (library, ids) = library(folder.path(), count);
        library
            .run(move |opened| opened.store.set_places(places, &index))
            .recv_blocking()
            .expect("run")
            .expect("set");

        // Stopped (on quit): nothing more is named.
        let namer = Namer::default();
        namer.stop();
        assert_eq!(name_unnamed(&library, &namer.stop), 0);
        assert_eq!(place_of(&library, ids[0]), None);

        // The next run names them all.
        assert_eq!(name_unnamed(&library, &AtomicBool::new(false)), count);
        assert!(place_of(&library, ids[count - 1]).is_some());
    }
}
