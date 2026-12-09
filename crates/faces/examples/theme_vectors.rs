// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Computes theme vectors for a list of photos, for calibrating tag
//! suggestions on aggregate statistics.
//!
//! `theme_vectors MODEL OUTPUT WORKERS THUMBNAILS < list`, where each line
//! of the list is `id<TAB>path` and THUMBNAILS a folder that caches the
//! photos' thumbnails under their ids, as the application's does: a photo
//! is described from its thumbnail. Writes, for each photo described, its id as a
//! little-endian i64 then its 384 little-endian f32. Prints only counts
//! and timings, never a path.

use std::io::{BufRead, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Instant;

use glister_faces::theme::ThemeEmbedder;
use glister_media::ThumbnailCache;

fn main() {
    let arguments: Vec<String> = std::env::args().collect();
    let [_, model, output, workers, thumbnails] = arguments.as_slice() else {
        eprintln!("usage: theme_vectors MODEL OUTPUT WORKERS THUMBNAILS < list");
        std::process::exit(2);
    };
    let thumbnails = ThumbnailCache::new(PathBuf::from(thumbnails));
    let workers: usize = workers.parse().expect("WORKERS is a number");
    let model = PathBuf::from(model);
    // Paths are bytes: Linux file names need not be UTF-8.
    let list: Vec<(i64, PathBuf)> = std::io::stdin()
        .lock()
        .split(b'\n')
        .map(|line| line.expect("a line"))
        .filter_map(|line| {
            let tab = line.iter().position(|&byte| byte == b'\t')?;
            let id = std::str::from_utf8(&line[..tab]).ok()?.parse().ok()?;
            let path = std::ffi::OsStr::from_bytes(&line[tab + 1..]);
            Some((id, PathBuf::from(path)))
        })
        .collect();
    let total = list.len();
    let queue = Arc::new(Mutex::new(list.into_iter()));
    let (results, received) = mpsc::channel();
    let started = Instant::now();
    let threads: Vec<_> = (0..workers)
        .map(|_| {
            let (queue, results, model) = (queue.clone(), results.clone(), model.clone());
            let thumbnails = thumbnails.clone();
            std::thread::spawn(move || {
                let mut embedder = ThemeEmbedder::new(&model, 1).expect("the model loads");
                loop {
                    let Some((id, path)) = queue.lock().expect("queue").next() else {
                        break;
                    };
                    let result = thumbnails
                        .unedited_picture(&id.to_string(), &path, &gio::Cancellable::new())
                        .map_err(glister_faces::FaceError::Decode)
                        .and_then(|picture| embedder.embed(&picture))
                        .map(|vector| (id, vector));
                    if results.send(result).is_err() {
                        break;
                    }
                }
            })
        })
        .collect();
    drop(results);
    let mut file = std::io::BufWriter::new(std::fs::File::create(output).expect("output"));
    let (mut done, mut failed) = (0, 0);
    for result in received {
        match result {
            Ok((id, vector)) => {
                file.write_all(&id.to_le_bytes()).expect("write");
                for value in vector.as_slice() {
                    file.write_all(&value.to_le_bytes()).expect("write");
                }
                done += 1;
            }
            Err(error) => {
                // The kind of the first failure only: a decode error may
                // name the file.
                if failed == 0 {
                    eprintln!("first failure: {}", failure_kind(&error));
                }
                failed += 1;
            }
        }
        if (done + failed) % 1000 == 0 {
            eprintln!(
                "{} / {total} in {:.0} s",
                done + failed,
                started.elapsed().as_secs_f64()
            );
        }
    }
    for thread in threads {
        thread.join().expect("worker");
    }
    let seconds = started.elapsed().as_secs_f64();
    println!(
        "described {done}, failed {failed}, {seconds:.0} s, {:.1} ms per photo per worker",
        seconds * 1000.0 * workers as f64 / (done + failed).max(1) as f64
    );
}

/// What failed, without the message, which may name the file.
fn failure_kind(error: &glister_faces::FaceError) -> String {
    match error {
        glister_faces::FaceError::Runtime(message) => format!("runtime: {message}"),
        glister_faces::FaceError::Model(message) => format!("model: {message}"),
        glister_faces::FaceError::Decode(_) => "decode".to_owned(),
    }
}
