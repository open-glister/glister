// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Writes metadata beside the originals, which stay untouched byte for
//! byte: the values the user edited (capture time, title, comment) go to
//! the file's XMP sidecar, with standard properties only, and come back out
//! of it once they are no longer edits ([`write_values`]); the tags, as
//! keywords merged with those other programs wrote there
//! ([`write_keywords`]).
//!
//! Writing into the files themselves ("Flatten") is a later part of this
//! crate (`docs/research/metadata-writer.md`).

#![forbid(unsafe_code)]

mod sidecar;
mod xmp_text;

pub use sidecar::{
    Keywords, Refusal, SidecarError, Values, Written, sidecar_path, write_keywords, write_values,
    xmp_date,
};
pub use xmp_text::Unsupported;

#[cfg(test)]
mod fixtures;
