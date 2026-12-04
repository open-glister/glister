// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The edits made in Shotwell (#29), read from the library for the
//! thumbnails, the viewer and exported copies, which render them.

use std::{collections::HashMap, sync::Arc};

use glister_domain::MediaItemId;
use glister_library_store::{LibraryStore, StoreResult};
use glister_media::{Edited, metadata::Orientation};

/// A photo shown with Shotwell's edits.
pub(crate) struct EditedPhoto {
    pub(crate) edited: Arc<Edited>,
    /// Width over height once edited; `None` while its size is unknown.
    pub(crate) aspect_ratio: Option<f32>,
}

/// The photos whose Shotwell edits change what they show, by item: one
/// query, whatever the library's size.
pub(crate) fn read(store: &LibraryStore) -> StoreResult<HashMap<MediaItemId, EditedPhoto>> {
    Ok(store
        .shotwell_edits()?
        .into_iter()
        .filter_map(|photo| {
            let orientation = Orientation::from_exif(u32::from(photo.orientation.exif()))?;
            let edited = Edited::from_shotwell(&photo.transformations, orientation)?;
            let aspect_ratio = photo.pixel_size.map(|size| {
                let (width, height) = edited.displayed_size(size.width(), size.height());
                width as f32 / height.max(1) as f32
            });
            Some((
                photo.item,
                EditedPhoto {
                    edited: Arc::new(edited),
                    aspect_ratio,
                },
            ))
        })
        .collect())
}
