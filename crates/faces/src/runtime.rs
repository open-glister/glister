// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! ONNX Runtime, loaded from Debian's own package at run time.
//!
//! `ort` is built with `load-dynamic` and `api-23`: nothing links against
//! ONNX Runtime at build time, and the first face job `dlopen`s the system
//! library by its soname. Processes that never analyse faces (the window)
//! never load it. The soname pins the ABI; the package must depend on the
//! matching `libonnxruntime1.23` by hand, since `dh_shlibdeps` cannot see a
//! `dlopen`. `ort`'s minimum is the API version, so a newer library (1.27
//! in experimental) also loads once the soname here is moved to it.
//!
//! Only the CPU execution provider is used. The small models gain nothing
//! from intra-op threads, so callers run one engine per worker thread.

use std::path::Path;
use std::sync::OnceLock;

use ort::environment::Environment;
use ort::session::Session;
use ort::session::builder::GraphOptimizationLevel;

use crate::FaceError;

/// Soname of Debian's ONNX Runtime package (`libonnxruntime1.23`).
pub const ONNX_RUNTIME_LIBRARY: &str = "libonnxruntime.so.1.23";

/// The process-wide environment: ONNX Runtime allows one per process.
fn environment() -> Result<&'static Environment, FaceError> {
    static ENVIRONMENT: OnceLock<Result<Environment, String>> = OnceLock::new();
    ENVIRONMENT
        .get_or_init(|| {
            let builder =
                ort::init_from(ONNX_RUNTIME_LIBRARY).map_err(|error| error.to_string())?;
            builder
                .with_name("glister-faces")
                // A no-op outside Microsoft's Windows builds; explicit anyway.
                .with_telemetry(false)
                .build()
                .map_err(|error| error.to_string())
        })
        .as_ref()
        .map_err(|message| FaceError::Runtime(message.clone()))
}

/// A CPU session for `model` running on at most `threads` threads.
pub(crate) fn session(model: &Path, threads: usize) -> Result<Session, FaceError> {
    let environment = environment()?;
    let build = || -> ort::Result<Session> {
        Session::builder(environment)?
            .with_optimization_level(GraphOptimizationLevel::All)?
            .with_intra_threads(threads.max(1))?
            // Idle-priority work must not spin on cores it is not using.
            .with_intra_op_spinning(false)?
            .commit_from_file(model)
    };
    build().map_err(|error| FaceError::Runtime(format!("{}: {error}", model.display())))
}
