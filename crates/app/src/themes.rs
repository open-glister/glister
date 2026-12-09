// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Tag suggestions: what each photo shows, described in the background,
//! and the photos that look like a tag's own.
//!
//! The [`Describer`] gives each photo out of the Trash a theme vector
//! (`glister_faces::theme`), from its thumbnail in the grid's cache
//! (rendered and cached if the grid has not yet), newest first, in a
//! `glister-themes-worker`
//! process that lives as long as the pass: what the models and the
//! decoding held goes back to the system with it. The worker runs as
//! many threads as "Settings → Background work" gives, read again before
//! each batch, at idle CPU and I/O priority. The indexer asks it to run once it has read the
//! files, so new imports are described too. A photo that cannot be
//! decoded is recorded as such; one whose file is not there now is tried
//! again next time. Nothing is described without the model, nor while
//! tag suggestions are off in the settings: what was described is kept.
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
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

use glister_domain::MediaItemId;
use glister_faces::{
    Embedding,
    theme::{self, Describe, Described, THEME_EMBEDDER_ID, Theme},
};
use glister_library_store::{LibraryStore, StoreResult, UnreadFile};
use glister_media::ThumbnailCache;

use crate::{
    heavy::background_threads,
    library::{Library, Rerun},
    source::{item_id, thumbnail_key},
};

/// The worker executable, installed beside `glister`.
const WORKER_NAME: &str = "glister-themes-worker";

/// Photos described between two looks at the settings and the power: few
/// enough that turning suggestions off, or quitting, stops the work
/// within seconds.
const BATCH: usize = 32;

/// The tag's photos a candidate is compared with, its closest ones.
pub(crate) const CLOSEST: usize = 3;
/// A tag is matched once this many of its photos are described.
pub(crate) const MIN_EXAMPLES: usize = 3;
/// Photos less alike are not offered.
pub(crate) const MIN_SIMILARITY: f32 = 0.7;
/// Photos offered at most at once, best first: more than a review takes.
pub(crate) const MAX_SUGGESTIONS: usize = 200;

/// Describes the photos not described yet, in a `glister-themes-worker`
/// process at idle priority. One pass runs at a time: asked while it
/// runs, it looks again once done.
#[derive(Clone)]
pub(crate) struct Describer {
    rerun: Rerun,
    /// The model file, once known.
    model: Arc<Mutex<Option<PathBuf>>>,
    stop: Arc<AtomicBool>,
    /// The grid's thumbnails: a photo is described from its own.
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
    if !enabled(library) {
        return;
    }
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
    let mut worker: Option<Worker> = None;
    let mut described = 0;
    for batch in files.chunks(BATCH) {
        // Turned off meanwhile: the rest waits to be turned on. On
        // battery, as the face scanner pauses: the rest waits for the
        // next pass (the next photos read, the next start).
        if stop.load(Ordering::Relaxed)
            || !enabled(library)
            || glister_face_scanner::power::on_battery()
        {
            break;
        }
        // The setting is read again before each batch: a worker started
        // for another number of threads is replaced.
        let threads = background_threads(library);
        if worker
            .as_ref()
            .is_some_and(|worker| worker.threads != threads)
        {
            worker = None;
        }
        let worker = match &mut worker {
            Some(worker) => worker,
            // A model per photo at most: an import of one photo loads one.
            none => match Worker::start(model, thumbnails, threads, batch.len()) {
                Ok(worker) => none.insert(worker),
                Err(error) => {
                    eprintln!("glister: cannot start {WORKER_NAME}: {error}");
                    break;
                }
            },
        };
        let (themes, complete) = worker.describe(&root, batch);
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
        if !complete {
            eprintln!("glister: {WORKER_NAME} stopped: the photos left are described next time");
            break;
        }
    }
    glister_profiler::profile!(
        "themes: {described} of {} photos described in {:.0}ms",
        files.len(),
        started.elapsed().as_secs_f64() * 1000.0
    );
}

/// Whether tag suggestions are on in the settings.
fn enabled(library: &Library) -> bool {
    library
        .run(|opened| opened.store.tag_suggestions_enabled())
        .recv_blocking()
        .is_ok_and(|enabled| enabled.unwrap_or(false))
}

/// What to record of photos: each one's theme, or none if it cannot be
/// decoded.
type Themes = Vec<(MediaItemId, Option<Vec<f32>>)>;

/// A `glister-themes-worker` process: dropping this closes its input,
/// which ends it, and waits for it.
struct Worker {
    child: Child,
    requests: Option<ChildStdin>,
    answers: BufReader<ChildStdout>,
    /// What "Settings → Background work" gave when it started.
    threads: usize,
}

impl Worker {
    /// Starts the worker beside the running executable, with a model per
    /// thread, `photos` at most.
    fn start(
        model: &Path,
        thumbnails: &ThumbnailCache,
        threads: usize,
        photos: usize,
    ) -> std::io::Result<Self> {
        let mut child = Command::new(std::env::current_exe()?.with_file_name(WORKER_NAME))
            .arg("--model")
            .arg(model)
            .arg("--thumbnails")
            .arg(thumbnails.root())
            .arg("--threads")
            .arg(threads.min(photos).max(1).to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        Ok(Self {
            requests: child.stdin.take(),
            answers: BufReader::new(child.stdout.take().expect("piped")),
            child,
            threads,
        })
    }

    /// What to record of `files`: a photo's theme, or none if it cannot
    /// be decoded; nothing if it cannot be read now. And whether the
    /// worker answered for every file: it did not if it died.
    fn describe(&mut self, root: &Path, files: &[UnreadFile]) -> (Themes, bool) {
        let (Some(requests), answers, child) =
            (self.requests.as_mut(), &mut self.answers, &mut self.child)
        else {
            return (Vec::new(), false);
        };
        let mut themes = Vec::with_capacity(files.len());
        // Sent from a thread of its own: the worker answers the first
        // photos while the last are still being sent, and neither pipe
        // may fill while its other end waits.
        let complete = std::thread::scope(|scope| {
            scope.spawn(move || {
                for (id, file) in (0..).zip(files) {
                    let request = Describe {
                        id,
                        path: file.path.resolve(root),
                        key: thumbnail_key(item_id(file.id)),
                    };
                    // A worker that died takes nothing more.
                    if requests.write_all(&theme::line(&request)).is_err() {
                        break;
                    }
                }
            });
            let mut line = String::new();
            for _ in files {
                line.clear();
                let answer = match answers.read_line(&mut line) {
                    Ok(read) if read > 0 => theme::message::<Described>(&line),
                    _ => None,
                };
                let Some((file, theme)) = answer.and_then(|answer| {
                    Some((files.get(usize::try_from(answer.id).ok()?)?, answer.theme))
                }) else {
                    // Its output ended, or is not an answer. Killed, it
                    // takes no request either, which ends the sending.
                    let _ = child.kill();
                    return false;
                };
                match theme {
                    Theme::Vector(vector) => themes.push((file.id, Some(vector))),
                    Theme::Undecodable => themes.push((file.id, None)),
                    Theme::Unread => {}
                }
            }
            true
        });
        (themes, complete)
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.requests = None;
        let _ = self.child.wait();
    }
}

/// The photos to suggest for the tag whose photos are `members`, among
/// the photos described, `vectors`: those without it, most alike first.
/// Takes a while on a large tag: never on the library's thread.
pub(crate) fn suggestions(
    members: &[MediaItemId],
    vectors: Vec<(MediaItemId, Embedding)>,
) -> Vec<MediaItemId> {
    let members: std::collections::HashSet<MediaItemId> = members.iter().copied().collect();
    let (examples, candidates): (Vec<_>, Vec<_>) = vectors
        .into_iter()
        .partition(|(id, _)| members.contains(id));
    rank(&examples, &candidates)
}

/// The theme vectors to match tags against ([`suggestions`]).
pub(crate) fn vectors(store: &LibraryStore) -> StoreResult<Vec<(MediaItemId, Embedding)>> {
    let vectors = store.theme_vectors(THEME_EMBEDDER_ID)?;
    Ok(vectors
        .into_iter()
        .map(|(id, vector)| (id, Embedding::from_stored(vector)))
        .collect())
}

/// `candidates` alike enough to `examples`, most alike first.
fn rank(
    examples: &[(MediaItemId, Embedding)],
    candidates: &[(MediaItemId, Embedding)],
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
fn closeness(vector: &Embedding, examples: &[(MediaItemId, Embedding)]) -> f32 {
    let mut best = [f32::NEG_INFINITY; CLOSEST];
    for (_, example) in examples {
        let similarity = vector.similarity(example);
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
    fn at(angle: f32) -> Embedding {
        let mut vector = vec![0.0; 384];
        vector[0] = angle.cos();
        vector[1] = angle.sin();
        Embedding::from_stored(vector)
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

    /// "Find suggestions" on a large tag at the reference scale: 50,000
    /// photos described, 2,600 of them carrying the tag. Prints its time:
    /// `cargo test --release -p glister-app suggestions_at_scale -- --ignored --nocapture`.
    #[test]
    #[ignore = "a measurement; run in release with --nocapture"]
    fn suggestions_at_scale() {
        const PHOTOS: i64 = 50_000;
        const TAGGED: i64 = 2_600;
        // A small deterministic generator (xorshift64*).
        let mut state = 7_u64;
        let mut signed = move || {
            state ^= state >> 12;
            state ^= state << 25;
            state ^= state >> 27;
            let bits = state.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 40;
            bits as f32 / (1_u64 << 23) as f32 - 1.0
        };
        let vectors: Vec<_> = (1..=PHOTOS)
            .map(|photo| {
                let vector = (0..384).map(|_| signed()).collect();
                (id(photo), Embedding::normalized(vector).expect("non-zero"))
            })
            .collect();
        let members: Vec<_> = (1..=TAGGED).map(|photo| id(photo * 19)).collect();
        let started = Instant::now();
        let found = suggestions(&members, vectors);
        println!(
            "{PHOTOS} photos, {TAGGED} tagged: {} suggested in {:.0} ms",
            found.len(),
            started.elapsed().as_secs_f64() * 1000.0
        );
    }
}
