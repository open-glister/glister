// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! `glister-themes-worker --model FILE --thumbnails DIR [--threads N]`
//!
//! Describes photos and videos for tag suggestions at idle CPU and I/O priority,
//! away from the window: the models and what decoding allocates live
//! here, and go back to the system when the pass ends and this exits.
//! Each line of stdin is a [`Describe`], answered on stdout with one
//! [`Described`] ([`glister_faces::theme`]). Each of the N threads owns
//! one model running on one thread. It never touches the library
//! database.

use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use glister_faces::theme::{self, Describe, Described, Theme, ThemeEmbedder};
use glister_faces::{FaceError, priority};
use glister_media::{ThumbnailCache, ThumbnailError};

const USAGE: &str = "Usage: glister-themes-worker --model FILE --thumbnails DIR [--threads N]";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("glister-themes-worker: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let (model, thumbnails, threads) = parse_arguments(std::env::args_os().skip(1))?;
    // Before any thread exists, so every thread and subprocess inherits it.
    priority::make_current_thread_idle()
        .map_err(|error| format!("cannot lower priority: {error}"))?;
    let mut embedders = (0..threads)
        .map(|_| ThemeEmbedder::new(&model, 1))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    let thumbnails = ThumbnailCache::new(thumbnails);
    std::thread::scope(|scope| {
        for embedder in &mut embedders {
            let thumbnails = &thumbnails;
            scope.spawn(move || {
                // A thread that stops before the input ends leaves a
                // request unanswered, which the application would await
                // for ever: the worker ends instead, and is seen gone.
                let answered = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    answer_requests(embedder, thumbnails)
                }));
                if !matches!(answered, Ok(Ok(()))) {
                    if let Ok(Err(message)) = answered {
                        eprintln!("glister-themes-worker: {message}");
                    }
                    std::process::exit(1);
                }
            });
        }
    });
    Ok(())
}

/// Answers requests until the input ends. Each thread takes the next line:
/// reading a line, and writing an answer, are each done under their lock.
fn answer_requests(
    embedder: &mut ThemeEmbedder,
    thumbnails: &ThumbnailCache,
) -> Result<(), String> {
    let mut line = String::new();
    loop {
        line.clear();
        let read = std::io::stdin()
            .read_line(&mut line)
            .map_err(|error| format!("cannot read a request: {error}"))?;
        if read == 0 {
            return Ok(());
        }
        let request: Describe = theme::message(&line).ok_or("invalid request")?;
        let answer = theme::line(&Described {
            id: request.id,
            theme: describe(embedder, thumbnails, &request),
        });
        let mut stdout = std::io::stdout().lock();
        stdout
            .write_all(&answer)
            .and_then(|()| stdout.flush())
            .map_err(|error| format!("cannot write an answer: {error}"))?;
    }
}

fn describe(
    embedder: &mut ThemeEmbedder,
    thumbnails: &ThumbnailCache,
    request: &Describe,
) -> Theme {
    // The sandboxed decoders report a missing file as one they cannot
    // decode: it is tried again next time instead.
    if !request.path.is_file() {
        return Theme::Unread;
    }
    let cancellable = gio::Cancellable::new();
    let described = if request.video {
        // A vector for each frame along it, each frame let go once
        // described. One that fails leaves the video for another time.
        let mut vectors = Ok(Vec::new());
        glister_media::video_frames(&request.path, &cancellable, |frame| {
            if let Ok(described) = &mut vectors {
                match embedder.embed(&frame) {
                    Ok(vector) => described.push(vector.as_slice().to_vec()),
                    Err(error) => vectors = Err(error),
                }
            }
        })
        .map_err(FaceError::Decode)
        .and(vectors)
    } else {
        // From its cached thumbnail, rendered now if the grid has not
        // yet: one decode for the grid and this.
        thumbnails
            .unedited_picture(&request.key, &request.path, &cancellable)
            .map_err(FaceError::Decode)
            .and_then(|picture| embedder.embed(&picture))
            .map(|vector| vec![vector.as_slice().to_vec()])
    };
    match described {
        Ok(vectors) => Theme::Vectors(vectors),
        Err(FaceError::Decode(ThumbnailError::Decode(_))) => Theme::Undecodable,
        Err(FaceError::Decode(_)) => Theme::Unread,
        Err(error) => {
            eprintln!("glister-themes-worker: the theme model failed: {error}");
            Theme::Unread
        }
    }
}

fn parse_arguments(
    mut arguments: impl Iterator<Item = std::ffi::OsString>,
) -> Result<(PathBuf, PathBuf, usize), String> {
    let (mut model, mut thumbnails, mut threads) = (None, None, 1);
    while let Some(argument) = arguments.next() {
        let mut value = || {
            arguments
                .next()
                .ok_or(format!("an option needs a value\n{USAGE}"))
        };
        match argument.to_string_lossy().as_ref() {
            "--model" => model = Some(PathBuf::from(value()?)),
            "--thumbnails" => thumbnails = Some(PathBuf::from(value()?)),
            "--threads" => {
                threads = value()?
                    .to_str()
                    .and_then(|threads| threads.parse().ok())
                    .filter(|&threads| threads > 0)
                    .ok_or(format!("--threads takes a positive number\n{USAGE}"))?;
            }
            other => return Err(format!("unknown argument {other}\n{USAGE}")),
        }
    }
    match (model, thumbnails) {
        (Some(model), Some(thumbnails)) => Ok((model, thumbnails, threads)),
        _ => Err(format!("--model and --thumbnails are required\n{USAGE}")),
    }
}
