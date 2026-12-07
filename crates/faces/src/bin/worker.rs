// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! `glister-faces-worker --models DIR [--threads N]`
//!
//! Analyses photos, and boxes in them, for faces at idle CPU and I/O priority, away from the
//! window: ONNX Runtime is loaded only here, and a crash in it cannot take
//! the application down. Requests and responses are JSON lines on stdin and
//! stdout ([`glister_faces::protocol`]). Each of the N threads owns one
//! engine running its models on one thread: the small models do not gain
//! from intra-op threads. It never touches the library database.

use std::collections::VecDeque;
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex};

use glister_faces::geometry::Rect;
use glister_faces::protocol::{Request, Response};
use glister_faces::{FaceEngine, Models, priority};

const USAGE: &str = "Usage: glister-faces-worker --models DIR [--threads N]";

enum Job {
    Analyze(PathBuf),
    Embed(PathBuf, Rect),
}

/// Jobs waiting for a thread, shared by the reader and the workers.
#[derive(Default)]
struct Queue {
    jobs: VecDeque<(u64, Job)>,
    paused: bool,
    /// Stdin closed: no more jobs will come.
    closed: bool,
}

struct Shared {
    queue: Mutex<Queue>,
    changed: Condvar,
}

impl Shared {
    /// The next job once one is available and the worker is not paused;
    /// `None` once stdin is closed.
    fn next(&self) -> Option<(u64, Job)> {
        let mut queue = self.queue.lock().expect("queue lock");
        loop {
            if queue.closed {
                return None;
            }
            if !queue.paused
                && let Some(job) = queue.jobs.pop_front()
            {
                return Some(job);
            }
            queue = self.changed.wait(queue).expect("queue lock");
        }
    }

    fn update(&self, change: impl FnOnce(&mut Queue)) {
        change(&mut self.queue.lock().expect("queue lock"));
        self.changed.notify_all();
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("glister-faces-worker: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let (models, threads) = parse_arguments(std::env::args().skip(1))?;
    // Before any thread exists, so every thread and subprocess inherits it.
    priority::make_current_thread_idle()
        .map_err(|error| format!("cannot lower priority: {error}"))?;
    let engines = (0..threads)
        .map(|_| FaceEngine::new(&models, 1))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;

    let mut stdout = std::io::stdout().lock();
    send(
        &mut stdout,
        &Response::Ready {
            detector: Models::DETECTOR_ID.into(),
            embedder: Models::EMBEDDER_ID.into(),
            threads,
        },
    )?;

    let shared = Arc::new(Shared {
        queue: Mutex::new(Queue::default()),
        changed: Condvar::new(),
    });
    let (results, responses) = mpsc::channel();
    for mut engine in engines {
        let (shared, results) = (Arc::clone(&shared), results.clone());
        std::thread::spawn(move || {
            // A thread that panics leaves its request unanswered, which
            // the scanner would await for ever: the worker ends instead,
            // and the scanner, seeing it gone, starts another.
            let answered = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                while let Some((id, job)) = shared.next() {
                    let response = match job {
                        Job::Analyze(path) => engine
                            .analyze_file(&path)
                            .map(|faces| Response::Faces { id, faces }),
                        Job::Embed(path, bounds) => engine
                            .embed_box_in_file(&path, bounds)
                            .map(|face| Response::Embedded { id, face }),
                    }
                    .unwrap_or_else(|error| Response::Failed {
                        id,
                        error: error.to_string(),
                    });
                    if results.send(response).is_err() {
                        return;
                    }
                }
            }));
            if answered.is_err() {
                std::process::exit(1);
            }
        });
    }
    drop(results);

    let reader = Arc::clone(&shared);
    let input = std::thread::spawn(move || -> Result<(), String> {
        let outcome = read_requests(&reader);
        // Whatever ended the input, stop the workers.
        reader.update(|queue| {
            queue.closed = true;
            queue.jobs.clear();
        });
        outcome
    });

    // Ends once every worker has returned and dropped its sender.
    for response in responses {
        send(&mut stdout, &response)?;
    }
    input
        .join()
        .map_err(|_| "request reader panicked".to_string())?
}

fn read_requests(shared: &Shared) -> Result<(), String> {
    for line in std::io::stdin().lock().lines() {
        let line = line.map_err(|error| format!("cannot read a request: {error}"))?;
        if line.trim().is_empty() {
            continue;
        }
        let request: Request =
            serde_json::from_str(&line).map_err(|error| format!("invalid request: {error}"))?;
        shared.update(|queue| match request {
            Request::Analyze { id, path } => queue.jobs.push_back((id, Job::Analyze(path))),
            Request::Embed { id, path, bounds } => {
                queue.jobs.push_back((id, Job::Embed(path, bounds)));
            }
            Request::Pause => queue.paused = true,
            Request::Resume => queue.paused = false,
        });
    }
    Ok(())
}

fn send(output: &mut impl Write, response: &Response) -> Result<(), String> {
    let mut line = serde_json::to_vec(response).map_err(|error| error.to_string())?;
    line.push(b'\n');
    output
        .write_all(&line)
        .and_then(|()| output.flush())
        .map_err(|error| format!("cannot write a response: {error}"))
}

fn parse_arguments(mut arguments: impl Iterator<Item = String>) -> Result<(Models, usize), String> {
    let mut models = None;
    // One unless told: the scanner passes what "Settings → Background
    // work" gives.
    let mut threads = 1;
    while let Some(argument) = arguments.next() {
        let mut value = || {
            arguments
                .next()
                .ok_or(format!("{argument} needs a value\n{USAGE}"))
        };
        match argument.as_str() {
            "--models" => models = Some(Models::in_directory(value()?.as_ref())),
            "--threads" => {
                threads = value()?
                    .parse()
                    .ok()
                    .filter(|&n| n > 0)
                    .ok_or(format!("--threads takes a positive number\n{USAGE}"))?;
            }
            _ => return Err(format!("unknown argument {argument}\n{USAGE}")),
        }
    }
    let models = models.ok_or(format!("--models is required\n{USAGE}"))?;
    Ok((models, threads))
}
