// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Messages between the application and `glister-faces-worker`: one JSON
//! object per line, requests on the worker's stdin, responses on its
//! stdout.
//!
//! - The worker first answers [`Response::Ready`] once both models load.
//! - [`Request::Analyze`] queues a photo. Each gets exactly one
//!   [`Response::Faces`] or [`Response::Failed`] with the same `id`, in
//!   completion order.
//! - [`Request::Pause`] takes effect between photos: those in progress
//!   finish and are reported, no other starts until [`Request::Resume`].
//! - Closing stdin stops the worker: queued photos are dropped, those in
//!   progress are reported, then it exits.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::engine::Face;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Request {
    Analyze { id: u64, path: PathBuf },
    Pause,
    Resume,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Response {
    Ready {
        /// Detector and embedder identities: embeddings and thresholds
        /// belong to this pair.
        detector: String,
        embedder: String,
        threads: usize,
    },
    Faces {
        id: u64,
        faces: Vec<Face>,
    },
    Failed {
        id: u64,
        error: String,
    },
}

#[cfg(test)]
mod tests {
    use super::{Request, Response};

    #[test]
    fn lines_round_trip() {
        let request = Request::Analyze {
            id: 7,
            path: "/photos/a.jpg".into(),
        };
        let line = serde_json::to_string(&request).expect("serialisable");
        assert_eq!(line, r#"{"analyze":{"id":7,"path":"/photos/a.jpg"}}"#);
        assert_eq!(serde_json::from_str::<Request>(&line).ok(), Some(request));
        assert_eq!(
            serde_json::from_str::<Request>(r#""pause""#).ok(),
            Some(Request::Pause)
        );
        let failed = Response::Failed {
            id: 7,
            error: "cannot decode".into(),
        };
        let line = serde_json::to_string(&failed).expect("serialisable");
        assert_eq!(serde_json::from_str::<Response>(&line).ok(), Some(failed));
    }
}
