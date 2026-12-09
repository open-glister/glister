// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Tag suggestions: what each photo and video shows, described in the
//! background, and the ones that look like a tag's own.
//!
//! The [`Describer`] gives each item out of the Trash its theme vectors
//! (`glister_faces::theme`): a photo one, from its thumbnail in the
//! grid's cache (rendered and cached if the grid has not yet); a video
//! one for each frame looked at along it (`glister_media::video_frames`),
//! of which only the vectors are kept. Newest first, in a
//! `glister-themes-worker` process that lives as long as the pass: what
//! the models and the decoding held goes back to the system with it. The
//! worker runs as many threads as "Settings → Background work" gives,
//! read again before each batch, at idle CPU and I/O priority. The
//! indexer asks it to run once it has read the files, so new imports are
//! described too. An item that cannot be decoded is recorded as such; one
//! whose file is not there now is tried again next time. Nothing is
//! described without the model, nor while tag suggestions are off in the
//! settings: what was described is kept.
//!
//! [`suggestions`] ranks the items without a tag by how much they look
//! like the items that have it: the mean of their [`CLOSEST`] best
//! similarities to the tag's items, so a tag whose photos look several
//! ways (car interiors, car exteriors) finds each kind. Measured on a
//! real library's tags (counts only), this found back far more of a
//! tag's own hidden photos than comparing with the tag's mean. Only a tag
//! with [`MIN_EXAMPLES`] items described is matched, and only items
//! scoring [`MIN_SIMILARITY`] are offered.
//!
//! A video counts by its best frame, on both sides: it is offered when
//! any of its frames looks like the tag, and as an example it counts
//! once, however many of its frames are alike. Measured on a real
//! library's tagged videos (counts only): ranked against their tag's
//! photos, the best of a frame every 5 s scores 0.940 (area under the
//! curve; photos among photos, 0.943), the poster frame alone 0.917 and
//! the mean of the frames 0.928; counting a tagged video's frames as so
//! many examples offered a third more videos that do not have the tag.

use std::{
    io::{BufRead, BufReader, Write},
    ops::Range,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Instant,
};

use glister_domain::{MediaItemId, MediaKind};
use glister_faces::theme::{self, Describe, THEME_EMBEDDER_ID, Theme};
use glister_library_store::{LibraryStore, StoreResult, THEME_VALUES, UnreadFile};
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

/// The tag's items a candidate is compared with, its closest ones.
pub(crate) const CLOSEST: usize = 3;
/// A tag is matched once this many of its items are described.
pub(crate) const MIN_EXAMPLES: usize = 3;
/// Items less alike are not offered.
pub(crate) const MIN_SIMILARITY: f32 = 0.7;
/// Items offered at most at once, best first: more than a review takes.
pub(crate) const MAX_SUGGESTIONS: usize = 200;

/// Describes the items not described yet, in a `glister-themes-worker`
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

    /// Describes the photos and videos not described yet.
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
            .items_without_theme(THEME_EMBEDDER_ID)
            .map(|files| (opened.root.clone(), files))
    });
    let (root, files) = match pending.recv_blocking() {
        Ok(Ok((Some(root), files))) => (root, files),
        Ok(Ok((None, _))) | Err(_) => return,
        Ok(Err(error)) => {
            eprintln!("glister: cannot list the items to describe: {error}");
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
            // A model per item at most: an import of one photo loads one.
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
                eprintln!("glister: cannot store the items' themes: {error}");
                break;
            }
            Err(_) => break,
        }
        if !complete {
            eprintln!("glister: {WORKER_NAME} stopped: the items left are described next time");
            break;
        }
    }
    glister_profiler::profile!(
        "themes: {described} of {} items described in {:.0}ms",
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

/// What to record of items: each one's theme vectors, none if it cannot
/// be decoded.
type Themes = Vec<(MediaItemId, Vec<Vec<f32>>)>;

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

    /// What to record of `files`: an item's theme vectors, none if it
    /// cannot be decoded; nothing if it cannot be read now. And whether the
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
                        video: file.kind == MediaKind::Video,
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
                    Ok(read) if read > 0 => theme::message::<theme::Described>(&line),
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
                    Theme::Vectors(vectors) => themes.push((file.id, vectors)),
                    Theme::Undecodable => themes.push((file.id, Vec::new())),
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

/// The items described, to match tags against ([`suggestions`]): each
/// one's vectors, one for a photo, one for each frame looked at in a
/// video, as the library stores them, a signed byte for each value.
/// Compared as they are: two vectors' product is a sum of whole numbers,
/// which the compiler vectorises, over a quarter of the memory floats
/// would take.
pub(crate) struct Described {
    /// Each item, and which of the vectors are its own.
    items: Vec<(MediaItemId, Range<usize>)>,
    /// Every vector, [`THEME_VALUES`] values each.
    values: Vec<i8>,
    /// For each vector, 1 / its length: what makes a product a cosine.
    scales: Vec<f32>,
}

impl Described {
    /// From each item's vectors as stored
    /// (`LibraryStore::theme_vectors`).
    fn new(stored: Vec<(MediaItemId, Vec<u8>)>) -> Self {
        let mut described = Self {
            items: Vec::with_capacity(stored.len()),
            values: Vec::new(),
            scales: Vec::new(),
        };
        for (id, bytes) in stored {
            let first = described.scales.len();
            for vector in bytes.chunks_exact(THEME_VALUES) {
                let vector = vector.iter().map(|byte| *byte as i8);
                let squares: i32 = vector.clone().map(|value| i32::from(value).pow(2)).sum();
                // A vector without a direction is like nothing.
                let scale = if squares > 0 {
                    1.0 / (squares as f32).sqrt()
                } else {
                    0.0
                };
                described.scales.push(scale);
                described.values.extend(vector);
            }
            described.items.push((id, first..described.scales.len()));
        }
        described
    }

    fn vector(&self, index: usize) -> &[i8] {
        &self.values[index * THEME_VALUES..(index + 1) * THEME_VALUES]
    }

    /// Cosine similarity of two of the vectors, in −1..1.
    fn similarity(&self, a: usize, b: usize) -> f32 {
        // Two bytes' product fits 16 bits, and is widened only to be
        // summed: written so, the compiler multiplies eight values at a
        // time on any x86-64 (25 ns a pair of vectors, against 43 ns
        // widening first; 32-bit floats take 20 ns over four times the
        // memory).
        let product: i32 = self
            .vector(a)
            .chunks_exact(32)
            .zip(self.vector(b).chunks_exact(32))
            .map(|(a, b)| {
                let mut sum = 0;
                for (a, b) in a.iter().zip(b) {
                    sum += i32::from(i16::from(*a) * i16::from(*b));
                }
                sum
            })
            .sum();
        product as f32 * self.scales[a] * self.scales[b]
    }
}

/// The items described, to match tags against ([`suggestions`]).
pub(crate) fn described(store: &LibraryStore) -> StoreResult<Described> {
    Ok(Described::new(store.theme_vectors(THEME_EMBEDDER_ID)?))
}

/// The items to suggest for the tag whose items are `members`, among the
/// items described: those without it, most alike first. Takes a while on
/// a large tag: never on the library's thread.
pub(crate) fn suggestions(members: &[MediaItemId], described: &Described) -> Vec<MediaItemId> {
    let members: std::collections::HashSet<MediaItemId> = members.iter().copied().collect();
    let (examples, candidates): (Vec<_>, Vec<_>) = described
        .items
        .iter()
        .partition(|(id, _)| members.contains(id));
    if examples.len() < MIN_EXAMPLES {
        return Vec::new();
    }
    // Every example vector in a row, with the place of its item among
    // the examples: what each candidate vector is compared with.
    let examples: Vec<(usize, usize)> = examples
        .iter()
        .enumerate()
        .flat_map(|(item, (_, vectors))| vectors.clone().map(move |vector| (item, vector)))
        .collect();
    let (examples, candidates) = (&examples[..], &candidates[..]);
    // Each thread takes the next candidates not yet taken, a few at a
    // time: equal shares would not be equal work, a video counting for
    // as many photos as it has frames.
    const TAKEN_AT_ONCE: usize = 256;
    let next = AtomicUsize::new(0);
    let mut scored: Vec<(f32, MediaItemId)> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..glister_domain::processors_here())
            .map(|_| {
                scope.spawn(|| {
                    let mut scored = Vec::new();
                    while let Some(taken) = candidates
                        .get(next.fetch_add(TAKEN_AT_ONCE, Ordering::Relaxed)..)
                        .filter(|left| !left.is_empty())
                    {
                        for (id, vectors) in taken.iter().take(TAKEN_AT_ONCE) {
                            let closeness = vectors
                                .clone()
                                .map(|vector| closeness(described, vector, examples))
                                .fold(f32::NEG_INFINITY, f32::max);
                            if closeness >= MIN_SIMILARITY {
                                scored.push((closeness, *id));
                            }
                        }
                    }
                    scored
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

/// The mean of a vector's [`CLOSEST`] best similarities to the example
/// items, each counting once, by its own closest vector. `examples` has
/// every example vector with the place of its item, an item's together.
fn closeness(described: &Described, vector: usize, examples: &[(usize, usize)]) -> f32 {
    let mut best = [f32::NEG_INFINITY; CLOSEST];
    let mut keep = |similarity: f32| {
        if similarity > best[CLOSEST - 1] {
            best[CLOSEST - 1] = similarity;
            best.sort_by(|a, b| b.total_cmp(a));
        }
    };
    let (mut item, mut closest) = (0, f32::NEG_INFINITY);
    for &(of, example) in examples {
        if of != item {
            keep(closest);
            (item, closest) = (of, f32::NEG_INFINITY);
        }
        closest = closest.max(described.similarity(vector, example));
    }
    keep(closest);
    best.iter().sum::<f32>() / CLOSEST as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(value: i64) -> MediaItemId {
        MediaItemId::new(value).expect("positive")
    }

    /// The items described by vectors at these angles, in radians, in the
    /// first plane: as stored.
    fn at(items: &[(i64, &[f32])]) -> Described {
        let stored = items
            .iter()
            .map(|(item, angles)| {
                let mut bytes = Vec::new();
                for angle in *angles {
                    let mut vector = [0_u8; THEME_VALUES];
                    vector[0] = (angle.cos() * 127.0).round() as i8 as u8;
                    vector[1] = (angle.sin() * 127.0).round() as i8 as u8;
                    bytes.extend(vector);
                }
                (id(*item), bytes)
            })
            .collect();
        Described::new(stored)
    }

    #[test]
    fn photos_like_some_of_the_tags_are_offered_most_alike_first() {
        // Two looks: interiors near 0, exteriors near 2 radians.
        let described = at(&[
            (1, &[0.0]),
            (2, &[0.05]),
            (3, &[0.1]),
            (4, &[2.0]),
            (5, &[2.05]),
            (6, &[2.1]),
            (10, &[0.3]),
            (11, &[1.95]),
            (12, &[1.05]),
            (13, &[0.06]),
        ]);
        let tagged: Vec<_> = (1..=6).map(id).collect();
        // Each look finds its own; the photo between them matches neither.
        assert_eq!(suggestions(&tagged, &described), [id(13), id(11), id(10)]);
        // Too few examples: nothing.
        assert_eq!(suggestions(&tagged[..2], &described), Vec::new());
    }

    #[test]
    fn a_video_is_offered_for_its_best_frame() {
        let described = at(&[
            (1, &[0.0]),
            (2, &[0.05]),
            (3, &[0.1]),
            // It opens on something else, then shows the tag's look.
            (10, &[1.5, 1.2, 0.02]),
            // No frame of this one does, though their mean would.
            (11, &[-1.0, 1.1]),
            (12, &[0.3]),
        ]);
        assert_eq!(
            suggestions(&[id(1), id(2), id(3)], &described),
            [id(10), id(12)]
        );
    }

    #[test]
    fn a_tagged_video_is_one_example_however_many_frames_it_has() {
        let described = at(&[
            (1, &[0.0, 0.02, 0.04]),
            (2, &[0.9]),
            (3, &[1.0]),
            (10, &[0.03]),
            (11, &[0.9]),
        ]);
        // Its three frames are not three examples.
        assert_eq!(suggestions(&[id(1)], &described), Vec::new());
        // With two photos near 1 radian, the photo near them is offered
        // too: it would not be if the video's frames, all far from it,
        // were its three closest examples.
        assert_eq!(
            suggestions(&[id(1), id(2), id(3)], &described),
            [id(11), id(10)]
        );
    }

    /// "Find suggestions" on a large tag at the reference scale: 50,000
    /// photos and 2,000 videos of 6 frames described, 2,600 photos and 100
    /// videos carrying the tag. Prints its time:
    /// `cargo test --release -p glister-app suggestions_at_scale -- --ignored --nocapture`.
    #[test]
    #[ignore = "a measurement; run in release with --nocapture"]
    fn suggestions_at_scale() {
        const PHOTOS: i64 = 50_000;
        const VIDEOS: i64 = 2_000;
        const FRAMES: usize = 6;
        const TAGGED: i64 = 2_600;
        const TAGGED_VIDEOS: i64 = 100;
        // A small deterministic generator (xorshift64*).
        let mut state = 7_u64;
        let mut byte = move || {
            state ^= state >> 12;
            state ^= state << 25;
            state ^= state >> 27;
            (state.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 56) as u8
        };
        let stored: Vec<_> = (1..=PHOTOS + VIDEOS)
            .map(|item| {
                let frames = if item > PHOTOS { FRAMES } else { 1 };
                let bytes = (0..frames * THEME_VALUES).map(|_| byte()).collect();
                (id(item), bytes)
            })
            .collect();
        let members: Vec<_> = (1..=TAGGED)
            .map(|photo| id(photo * 19))
            .chain((1..=TAGGED_VIDEOS).map(|video| id(PHOTOS + video * 20)))
            .collect();
        let started = Instant::now();
        let described = Described::new(stored);
        let built = started.elapsed();
        let found = suggestions(&members, &described);
        println!(
            "{PHOTOS} photos, {VIDEOS} videos of {FRAMES} frames, {TAGGED} photos and \
             {TAGGED_VIDEOS} videos tagged: {} suggested in {:.0} ms, {:.0} ms of it \
             laying the vectors out",
            found.len(),
            started.elapsed().as_secs_f64() * 1000.0,
            built.as_secs_f64() * 1000.0
        );
    }
}
