// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Messages between the application and `glister-faces-worker`: one JSON
//! object per line, requests on the worker's stdin, responses on its
//! stdout.
//!
//! - The worker first answers [`Response::Ready`] once both models load.
//! - [`Request::Analyze`] queues a photo, [`Request::Embed`] one face of
//!   it. Each gets exactly one [`Response::Faces`] or [`Response::Embedded`],
//!   or [`Response::Failed`], with the same `id`, in completion order.
//! - [`Request::Pause`] takes effect between photos: those in progress
//!   finish and are reported, no other starts until [`Request::Resume`].
//! - Closing stdin stops the worker: queued photos are dropped, those in
//!   progress are reported, then it exits.
//!
//! A Linux path is any byte string, not necessarily UTF-8, so paths travel
//! as arrays of bytes rather than JSON strings.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::engine::Face;
use crate::geometry::Rect;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Request {
    /// Detects and embeds every face of a photo.
    Analyze {
        id: u64,
        #[serde(with = "path_bytes")]
        path: PathBuf,
    },
    /// Embeds the face inside `bounds`, fractions of the displayed picture:
    /// a box the user drew, or a face listed by
    /// [`crate::people::FaceSet::unembedded`] ([`crate::FaceEngine::embed_box`]).
    Embed {
        id: u64,
        #[serde(with = "path_bytes")]
        path: PathBuf,
        bounds: Rect,
    },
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
    Embedded {
        id: u64,
        face: Face,
    },
    Failed {
        id: u64,
        error: String,
    },
}

/// A path as its raw bytes.
pub(crate) mod path_bytes {
    use std::ffi::OsString;
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    use std::path::{Path, PathBuf};

    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(path: &Path, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bytes(path.as_os_str().as_bytes())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<PathBuf, D::Error> {
        let bytes = Vec::<u8>::deserialize(deserializer)?;
        Ok(PathBuf::from(OsString::from_vec(bytes)))
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use std::path::PathBuf;

    use super::{Rect, Request, Response};

    #[test]
    fn lines_round_trip() {
        let request = Request::Analyze {
            id: 7,
            path: "/a.jpg".into(),
        };
        let line = serde_json::to_string(&request).expect("serialisable");
        assert_eq!(
            line,
            r#"{"analyze":{"id":7,"path":[47,97,46,106,112,103]}}"#
        );
        assert_eq!(serde_json::from_str::<Request>(&line).ok(), Some(request));
        // Latin-1 "café": not UTF-8, still a valid Linux file name.
        let request = Request::Analyze {
            id: 8,
            path: PathBuf::from(OsStr::from_bytes(b"/photos/caf\xe9.jpg")),
        };
        let line = serde_json::to_string(&request).expect("serialisable");
        assert_eq!(serde_json::from_str::<Request>(&line).ok(), Some(request));
        let request = Request::Embed {
            id: 9,
            path: "/a.jpg".into(),
            bounds: Rect {
                x: 0.25,
                y: 0.5,
                width: 0.125,
                height: 0.25,
            },
        };
        let line = serde_json::to_string(&request).expect("serialisable");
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
