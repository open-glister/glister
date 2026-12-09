// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! `cargo xtask fetch-models`: downloads the pinned face and theme models
//! and the public-domain face test photos, and checks every file's SHA-256.
//!
//! Neither is committed: the models weigh 64 MB, and the photos are only
//! test input. Sources and licences: `docs/models.md`. Files already
//! present with the right hash are kept; a download is written beside its
//! target and renamed into place only once verified. Needs `curl`.

use std::fs;
use std::io::Read;
use std::path::Path;
use std::process::Command;

use sha2::{Digest, Sha256};

use crate::workspace_root;

pub(crate) struct Asset {
    /// Directory under the workspace root.
    pub(crate) directory: &'static str,
    pub(crate) file: &'static str,
    pub(crate) url: &'static str,
    pub(crate) sha256: &'static str,
}

/// Detector: OpenCV Zoo at a pinned commit, served from Git LFS. The two
/// embedders: release `1` of `open-glister/glister-models`, where they are kept
/// with their weights stored as 16-bit floats (`docs/models.md`). Photos:
/// Wikimedia Commons
/// originals.
const ASSETS: &[Asset] = &[
    Asset {
        directory: "models",
        file: "face_detection_yunet_2026may.onnx",
        url: "https://media.githubusercontent.com/media/opencv/opencv_zoo/48b10fa505aeb51fbd127fc60a5c660040e823b7/models/face_detection_yunet/face_detection_yunet_2026may.onnx",
        sha256: "ebafce4e3c118d6554634be5c27ab333b4c047a9a8c3faf1d7cf93101c22f0f0",
    },
    Asset {
        directory: "models",
        file: "face_recognition_sface_2021dec_f16.onnx",
        url: "https://github.com/open-glister/glister-models/releases/download/1/face_recognition_sface_2021dec_f16.onnx",
        sha256: "88f6a59e8eadfe4694091be9c72bf6d5fd1a2d29c1a9c0b96916316b4cd4db25",
    },
    Asset {
        directory: "models",
        file: "dinov2_small_f16.onnx",
        url: "https://github.com/open-glister/glister-models/releases/download/1/dinov2_small_f16.onnx",
        sha256: "4674886ab6e37eb6581bde639f999ad821f4178106820bc69da8d098d1fe79fd",
    },
    Asset {
        directory: "test-images/faces",
        file: "apollo11-crew.jpg",
        url: "https://upload.wikimedia.org/wikipedia/commons/3/3d/Apollo_11_Crew.jpg",
        sha256: "ba9ccc7c8accc044ebe71fbe402255d45f4cb0fec67f2c9afbfb4ed71d671784",
    },
    Asset {
        directory: "test-images/faces",
        file: "armstrong-portrait.jpg",
        url: "https://upload.wikimedia.org/wikipedia/commons/0/0d/Neil_Armstrong_pose.jpg",
        sha256: "2acf38e1ed3f9502daedb95cecdd4f69f1626f62241e4ce42a2ba3979b93dee0",
    },
    Asset {
        directory: "test-images/faces",
        file: "sts135-flight-deck.jpg",
        url: "https://upload.wikimedia.org/wikipedia/commons/b/b4/STS-135_crew_members_on_the_flight_deck.jpg",
        sha256: "ee9e1328fd70c5f795bf0400d50ceb2b431a756140e37148f8b8f11719aa3834",
    },
    Asset {
        directory: "test-images/faces",
        file: "sts135-after-zero-g.jpg",
        url: "https://upload.wikimedia.org/wikipedia/commons/b/bd/STS-135_crew_back_from_zero-gravity.jpg",
        sha256: "035a3dae3c76ee3057feab7b1da40081cd42cb0ce2ec2c4a57da5f8b07dba143",
    },
    Asset {
        directory: "test-images/faces",
        file: "expedition65-crew.jpg",
        url: "https://upload.wikimedia.org/wikipedia/commons/6/67/Expedition_65_inflight_crew_portrait_%281%29.jpg",
        sha256: "09ad403329ccd39dc080c9b2c12b6b46e9212538e4122cfb63f8a156825f90b2",
    },
    Asset {
        directory: "test-images/faces",
        file: "nasa-2017-class.jpg",
        url: "https://upload.wikimedia.org/wikipedia/commons/1/16/2017_class_of_NASA_astronauts_in_January_2020.jpg",
        sha256: "40352dadcd64c861cef750f8d4983c57f7160076cb6ae8bd158c88ef8e775f24",
    },
];

/// Wikimedia asks for a descriptive user agent with a contact URL.
const USER_AGENT: &str = "glister-xtask (https://github.com/open-glister/glister)";

pub(crate) fn run() -> Result<(), String> {
    ASSETS.iter().try_for_each(fetch)
}

/// Downloads `asset` unless it is already present with the pinned hash.
pub(crate) fn fetch(asset: &Asset) -> Result<(), String> {
    let directory = workspace_root().join(asset.directory);
    let target = directory.join(asset.file);
    let shown = format!("{}/{}", asset.directory, asset.file);
    if target.exists() && sha256(&target)? == asset.sha256 {
        println!("{shown}: present");
        return Ok(());
    }
    fs::create_dir_all(&directory).map_err(|error| format!("{}: {error}", directory.display()))?;
    let partial = directory.join(format!("{}.part", asset.file));
    let status = Command::new("curl")
        .args(["--fail", "--location", "--silent", "--show-error"])
        .args(["--user-agent", USER_AGENT, "--output"])
        .arg(&partial)
        .arg(asset.url)
        .status()
        .map_err(|error| format!("cannot run curl: {error}"))?;
    if !status.success() {
        let _ = fs::remove_file(&partial);
        return Err(format!("{shown}: download failed ({status})"));
    }
    let actual = sha256(&partial)?;
    if actual != asset.sha256 {
        let _ = fs::remove_file(&partial);
        return Err(format!(
            "{shown}: SHA-256 {actual} does not match the pinned {}",
            asset.sha256
        ));
    }
    fs::rename(&partial, &target).map_err(|error| format!("{}: {error}", target.display()))?;
    println!("{shown}: downloaded and verified");
    Ok(())
}

fn sha256(path: &Path) -> Result<String, String> {
    let mut file = fs::File::open(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 1 << 16];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}
