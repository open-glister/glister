// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Tag suggestions: what each photo shows, described in the background,
//! and the photos that look like a tag's own.
//!
//! The [`Describer`] gives each photo out of the Trash a theme vector
//! (`glister_faces::theme`), newest first, on as many threads as "Settings
//! → Background work" gives, read again before each batch, at idle CPU
//! and I/O priority. The indexer asks it to run once it has read the
//! files, so new imports are described too. A photo that cannot be
//! decoded is recorded as such; one whose file is not there now is tried
//! again next time. Without the model, nothing is described.
//!
//! [`suggestions`] ranks the photos without a tag by how much they look
//! like the photos that have it: the mean of their [`CLOSEST`] best
//! similarities to the tag's photos, so a tag whose photos look several
//! ways (car interiors, car exteriors) finds each kind. Measured on a
//! real library's tags (counts only), this found back far more of a
//! tag's own hidden photos than comparing with the tag's mean. Only a tag
//! with [`MIN_EXAMPLES`] photos described is matched, and only photos
//! scoring [`MIN_SIMILARITY`] are offered.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

use glister_domain::MediaItemId;
use glister_faces::{
    FaceError,
    theme::{THEME_EMBEDDER_ID, ThemeEmbedder},
};
use glister_library_store::{LibraryStore, StoreResult, UnreadFile};
use glister_media::{ThumbnailCache, ThumbnailError};
use gtk::gio;

use crate::{
    heavy::background_threads,
    library::{INDEX_BATCH, Library, Rerun},
    source::{item_id, thumbnail_key},
};

/// The tag's photos a candidate is compared with, its closest ones.
pub(crate) const CLOSEST: usize = 3;
/// A tag is matched once this many of its photos are described.
pub(crate) const MIN_EXAMPLES: usize = 3;
/// Photos less alike are not offered.
pub(crate) const MIN_SIMILARITY: f32 = 0.7;
/// Photos offered at most at once, best first: more than a review takes.
pub(crate) const MAX_SUGGESTIONS: usize = 200;

/// Describes the photos not described yet, on threads of its own at idle
/// priority. One pass runs at a time: asked while it runs, it looks again
/// once done.
#[derive(Clone)]
pub(crate) struct Describer {
    rerun: Rerun,
    /// The model file, once known.
    model: Arc<Mutex<Option<PathBuf>>>,
    stop: Arc<AtomicBool>,
    /// The grid's thumbnails, which describe a picture other than a JPEG.
    thumbnails: ThumbnailCache,
}

impl Describer {
    pub(crate) fn new(thumbnails: ThumbnailCache) -> Self {
        Self {
            rerun: Rerun::default(),
            model: Arc::default(),
            stop: Arc::default(),
            thumbnails,
        }
    }

    /// Uses the model at `model`, if it exists, from now on.
    pub(crate) fn use_model(&self, model: PathBuf, library: &Library) {
        if !model.is_file() {
            eprintln!(
                "glister: no theme model at {}: tags get no suggestions",
                model.display()
            );
            return;
        }
        *self.model.lock().unwrap_or_else(|error| error.into_inner()) = Some(model);
        self.request(library);
    }

    /// Describes the photos not described yet.
    pub(crate) fn request(&self, library: &Library) {
        let Some(model) = self
            .model
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
        else {
            return;
        };
        let (library, stop, thumbnails) = (
            library.clone(),
            Arc::clone(&self.stop),
            self.thumbnails.clone(),
        );
        self.rerun.request("glister-themes", move || {
            // Only when nothing else wants the processor or the disk; the
            // decoders' and ONNX Runtime's threads inherit it.
            if let Err(error) = glister_faces::priority::make_current_thread_idle() {
                eprintln!("glister: tag suggestions run at normal priority: {error}");
            }
            describe_undescribed(&library, &model, &stop, &thumbnails);
        });
    }

    /// Describes nothing more after the batch under way: the rest waits
    /// for the next start.
    pub(crate) fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn describe_undescribed(
    library: &Library,
    model: &Path,
    stop: &AtomicBool,
    thumbnails: &ThumbnailCache,
) {
    let started = Instant::now();
    let pending = library.run(|opened| {
        opened
            .store
            .photos_without_theme(THEME_EMBEDDER_ID)
            .map(|files| (opened.root.clone(), files))
    });
    let (root, files) = match pending.recv_blocking() {
        Ok(Ok((Some(root), files))) => (root, files),
        Ok(Ok((None, _))) | Err(_) => return,
        Ok(Err(error)) => {
            eprintln!("glister: cannot list the photos to describe: {error}");
            return;
        }
    };
    if files.is_empty() {
        return;
    }
    // One model per thread; more are loaded when the setting asks for more.
    let mut embedders: Vec<ThemeEmbedder> = Vec::new();
    let mut described = 0;
    for batch in files.chunks(INDEX_BATCH) {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        // A model per photo at most: an import of one photo loads one.
        let threads = background_threads(library).min(batch.len());
        while embedders.len() < threads {
            match ThemeEmbedder::new(model, 1) {
                Ok(embedder) => embedders.push(embedder),
                Err(error) => {
                    eprintln!("glister: cannot load the theme model: {error}");
                    if embedders.is_empty() {
                        return;
                    }
                    break;
                }
            }
        }
        let using = threads.min(embedders.len());
        let themes = describe(&mut embedders[..using], &root, batch, thumbnails);
        let count = themes.len();
        let recorded =
            library.run(move |opened| opened.store.record_themes(THEME_EMBEDDER_ID, &themes));
        match recorded.recv_blocking() {
            Ok(Ok(())) => described += count,
            Ok(Err(error)) => {
                eprintln!("glister: cannot store the photos' themes: {error}");
                break;
            }
            Err(_) => break,
        }
    }
    glister_profiler::profile!(
        "themes: {described} of {} photos described in {:.0}ms",
        files.len(),
        started.elapsed().as_secs_f64() * 1000.0
    );
}

/// The themes of `files`, shared among `embedders`, one thread each.
fn describe(
    embedders: &mut [ThemeEmbedder],
    root: &Path,
    files: &[UnreadFile],
    thumbnails: &ThumbnailCache,
) -> Vec<(MediaItemId, Option<Vec<f32>>)> {
    let share = files.len().div_ceil(embedders.len().max(1)).max(1);
    std::thread::scope(|scope| {
        let handles: Vec<_> = embedders
            .iter_mut()
            .zip(files.chunks(share))
            .map(|(embedder, files)| {
                scope.spawn(move || {
                    files
                        .iter()
                        .filter_map(|file| theme(embedder, root, file, thumbnails))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|handle| handle.join().unwrap_or_default())
            .collect()
    })
}

/// What to record of `file`: its theme, or none if it cannot be decoded;
/// nothing if it cannot be read now.
fn theme(
    embedder: &mut ThemeEmbedder,
    root: &Path,
    file: &UnreadFile,
    thumbnails: &ThumbnailCache,
) -> Option<(MediaItemId, Option<Vec<f32>>)> {
    let path = file.path.resolve(root);
    // The sandboxed decoders report a missing file as one they cannot
    // decode: it is tried again next time instead.
    if !path.is_file() {
        return None;
    }
    // A picture other than a JPEG from its cached thumbnail: one decode
    // for the grid, Duplicates and this.
    let key = thumbnail_key(item_id(file.id));
    let described = match thumbnails.unedited_picture(&key, &path, &gio::Cancellable::new()) {
        Ok(Some(picture)) => embedder.embed(&picture),
        Ok(None) => embedder.embed_file(&path),
        Err(error) => Err(FaceError::Decode(error)),
    };
    match described {
        Ok(vector) => Some((file.id, Some(vector.as_slice().to_vec()))),
        Err(FaceError::Decode(ThumbnailError::Decode(_))) => Some((file.id, None)),
        Err(FaceError::Decode(_)) => None,
        Err(error) => {
            eprintln!("glister: the theme model failed: {error}");
            None
        }
    }
}

/// The photos to suggest for the tag whose photos are `members`, among
/// the photos described, `vectors`: those without it, most alike first.
/// Takes a while on a large tag: never on the library's thread.
pub(crate) fn suggestions(
    members: &[MediaItemId],
    vectors: Vec<(MediaItemId, Vec<f32>)>,
) -> Vec<MediaItemId> {
    let members: std::collections::HashSet<MediaItemId> = members.iter().copied().collect();
    let (examples, candidates): (Vec<_>, Vec<_>) = vectors
        .into_iter()
        .partition(|(id, _)| members.contains(id));
    rank(&examples, &candidates)
}

/// The theme vectors to match tags against ([`suggestions`]).
pub(crate) fn vectors(store: &LibraryStore) -> StoreResult<Vec<(MediaItemId, Vec<f32>)>> {
    store.theme_vectors(THEME_EMBEDDER_ID)
}

/// `candidates` alike enough to `examples`, most alike first.
fn rank(
    examples: &[(MediaItemId, Vec<f32>)],
    candidates: &[(MediaItemId, Vec<f32>)],
) -> Vec<MediaItemId> {
    if examples.len() < MIN_EXAMPLES {
        return Vec::new();
    }
    let threads = glister_domain::processors_here();
    let share = candidates.len().div_ceil(threads).max(1);
    let mut scored: Vec<(f32, MediaItemId)> = std::thread::scope(|scope| {
        let handles: Vec<_> = candidates
            .chunks(share)
            .map(|candidates| {
                scope.spawn(move || {
                    candidates
                        .iter()
                        .map(|(id, vector)| (closeness(vector, examples), *id))
                        .filter(|(score, _)| *score >= MIN_SIMILARITY)
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|handle| handle.join().unwrap_or_default())
            .collect()
    });
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.truncate(MAX_SUGGESTIONS);
    scored.into_iter().map(|(_, id)| id).collect()
}

/// The mean of `vector`'s [`CLOSEST`] best similarities to `examples`.
fn closeness(vector: &[f32], examples: &[(MediaItemId, Vec<f32>)]) -> f32 {
    let mut best = [f32::NEG_INFINITY; CLOSEST];
    for (_, example) in examples {
        let similarity: f32 = vector.iter().zip(example).map(|(a, b)| a * b).sum();
        if similarity > best[CLOSEST - 1] {
            best[CLOSEST - 1] = similarity;
            best.sort_by(|a, b| b.total_cmp(a));
        }
    }
    best.iter().sum::<f32>() / CLOSEST as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(value: i64) -> MediaItemId {
        MediaItemId::new(value).expect("positive")
    }

    /// A unit vector at `angle` radians in the first plane.
    fn at(angle: f32) -> Vec<f32> {
        let mut vector = vec![0.0; 384];
        vector[0] = angle.cos();
        vector[1] = angle.sin();
        vector
    }

    #[test]
    fn photos_like_some_of_the_tags_are_offered_most_alike_first() {
        // Two looks: interiors near 0, exteriors near 2 radians.
        let examples: Vec<_> = [0.0, 0.05, 0.1, 2.0, 2.05, 2.1]
            .iter()
            .enumerate()
            .map(|(index, &angle)| (id(index as i64 + 1), at(angle)))
            .collect();
        let candidates = vec![
            (id(10), at(0.3)),
            (id(11), at(1.95)),
            (id(12), at(1.05)),
            (id(13), at(0.06)),
        ];
        // Each look finds its own; the photo between them matches neither.
        assert_eq!(rank(&examples, &candidates), [id(13), id(11), id(10)]);
        // Too few examples: nothing.
        assert_eq!(rank(&examples[..2], &candidates), Vec::new());
    }
}
