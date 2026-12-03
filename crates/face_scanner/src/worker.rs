// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! One `glister-faces-worker` process, and the thread reading its answers.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc::Sender;
use std::thread;

use glister_faces::protocol::{Request, Response};

use crate::ScanConfig;

/// What the scanner's loop waits for.
pub(crate) enum Event {
    Response {
        worker: u32,
        response: Response,
    },
    /// The worker's output ended: it exited, crashed, or broke the
    /// protocol.
    WorkerGone {
        worker: u32,
    },
    /// The application asks the scanner to look for work again.
    Rescan,
    /// The application asks the scanner to stop.
    Stop,
}

pub(crate) struct Worker {
    child: Child,
    stdin: Option<ChildStdin>,
}

impl Worker {
    /// Starts a worker; its answers arrive on `events`, tagged with
    /// `generation` to tell them from a replaced worker's. It lowers its own
    /// CPU and I/O priority to idle before loading the models.
    pub(crate) fn spawn(
        config: &ScanConfig,
        generation: u32,
        events: Sender<Event>,
    ) -> std::io::Result<Worker> {
        let mut command = Command::new(&config.worker);
        command.arg("--models").arg(&config.models);
        if let Some(threads) = config.threads {
            command.arg("--threads").arg(threads.to_string());
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let stdout = child.stdout.take().expect("piped");
        let stdin = child.stdin.take();
        let reader = thread::Builder::new()
            .name("glister-faces-reader".to_owned())
            .spawn(move || {
                for line in BufReader::new(stdout).lines() {
                    let Ok(response) = line.map(|line| serde_json::from_str::<Response>(&line))
                    else {
                        break;
                    };
                    let Ok(response) = response else { break };
                    let event = Event::Response {
                        worker: generation,
                        response,
                    };
                    if events.send(event).is_err() {
                        return;
                    }
                }
                let _ = events.send(Event::WorkerGone { worker: generation });
            });
        if let Err(error) = reader {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
        Ok(Worker { child, stdin })
    }

    /// Sends one request. A worker that died cannot take it; the reader
    /// then reports it gone, which the scanner handles.
    pub(crate) fn send(&mut self, request: &Request) {
        let Some(stdin) = self.stdin.as_mut() else {
            return;
        };
        let mut line = serde_json::to_vec(request).expect("requests serialise");
        line.push(b'\n');
        let _ = stdin.write_all(&line).and_then(|()| stdin.flush());
    }

    /// Closes the worker's input: it reports the photos in progress, drops
    /// the queued ones and exits. Waits for it.
    pub(crate) fn stop(mut self) -> std::io::Result<ExitStatus> {
        self.stdin = None;
        self.child.wait()
    }

    /// Ends a worker whose output already ended, and returns how it exited.
    pub(crate) fn reap(mut self) -> std::io::Result<ExitStatus> {
        self.stdin = None;
        // It may still run if it broke the protocol rather than exiting.
        let _ = self.child.kill();
        self.child.wait()
    }
}
