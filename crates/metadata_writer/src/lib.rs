// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Writes metadata beside the originals, which stay untouched byte for
//! byte: the values the user edited go to the file's XMP sidecar
//! ([`write_capture_time`]), with standard properties only, and come back
//! out of it once they are no longer edits ([`remove_capture_time`]); the
//! tags, as keywords merged with those other programs wrote there
//! ([`write_keywords`]).
//!
//! Writing into the files themselves ("Flatten") is a later part of this
//! crate (`docs/research/metadata-writer.md`).

#![forbid(unsafe_code)]

mod sidecar;
mod xmp_text;

pub use sidecar::{
    Keywords, Refusal, SidecarError, Written, remove_capture_time, sidecar_path,
    write_capture_time, write_keywords, xmp_date,
};
pub use xmp_text::Unsupported;

#[cfg(test)]
mod fixtures;
