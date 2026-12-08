// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The photos shown otherwise than their file says, read from the library
//! for the thumbnails, the viewer and exported copies, which render them:
//! those with edits made in Shotwell (#29) or in Glister, and those
//! rotated in Glister (#15).

use std::{collections::HashMap, sync::Arc};

use glister_domain::MediaItemId;
use glister_library_store::{LibraryStore, StoreResult};
use glister_media::{Edited, metadata::Orientation};

/// A photo shown edited, or rotated in Glister.
pub(crate) struct EditedPhoto {
    pub(crate) edited: Arc<Edited>,
    /// Width over height once edited; `None` while its size is unknown.
    pub(crate) aspect_ratio: Option<f32>,
}

/// The photos whose edits change what they show and those rotated in
/// Glister, by item: one query, whatever the library's size.
pub(crate) fn read(store: &LibraryStore) -> StoreResult<HashMap<MediaItemId, EditedPhoto>> {
    Ok(store
        .edited_photos()?
        .into_iter()
        .filter_map(|photo| Some((photo.item, shown(&photo)?)))
        .collect())
}

/// How `photo` is shown: `None` when it is shown as its file says, as
/// any other.
pub(crate) fn shown(photo: &glister_library_store::EditedPhoto) -> Option<EditedPhoto> {
    let orientation = Orientation::from_exif(u32::from(photo.orientation.exif()))?;
    // Shotwell's edits are shown as the Glister edits that come closest.
    let edits = if photo.shotwell {
        glister_shotwell_import::edits::convert(&photo.transformations).edits
    } else {
        glister_edits::Edits::from_text(&photo.transformations)
    };
    // No edits to render: listed for its rotation alone.
    let edited = Edited::new(edits, orientation)
        .or_else(|| photo.turned.then(|| Edited::turned(orientation)))?;
    let aspect_ratio = photo.pixel_size.map(|size| {
        let (width, height) = edited.displayed_size(size.width(), size.height());
        width as f32 / height.max(1) as f32
    });
    Some(EditedPhoto {
        edited: Arc::new(edited),
        aspect_ratio,
    })
}
