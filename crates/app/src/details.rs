// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The library's items as the user interface shows them: timeline rows and
//! hover-card facts.

use glister_domain::{CaptureModes, MediaItem, MediaKind};
use glister_library_store::TimelineEntry;
use glister_ui_gtk::source::{
    BadgeKind, CaptureBadge, ImportBatch, ItemDetails, ItemId, LocalDateTime, MediaKind as UiKind,
    TimelineItem,
};

pub fn timeline_item(entry: &TimelineEntry) -> TimelineItem {
    TimelineItem {
        id: ItemId(entry.id.get() as u64),
        captured_at: LocalDateTime(entry.time.seconds()),
        aspect_ratio: entry.aspect_ratio,
        kind: match entry.kind {
            MediaKind::Photo => UiKind::Photo,
            MediaKind::Video => UiKind::Video {
                duration: entry.video_duration.unwrap_or_default(),
            },
        },
        favourite: entry.favourite,
        hidden: entry.hidden,
        dated: entry.dated,
        import: ImportBatch(entry.import_batch),
        replaced: false,
    }
}

/// The capture modes' badges, in the order the card shows them.
const BADGES: [(CaptureModes, &str, BadgeKind); 6] = [
    (CaptureModes::NIGHT, "Night Sight", BadgeKind::Mode),
    (CaptureModes::PORTRAIT, "Portrait", BadgeKind::Mode),
    (CaptureModes::PANORAMA, "Panorama", BadgeKind::Mode),
    (CaptureModes::MOTION_PHOTO, "Motion", BadgeKind::Mode),
    (CaptureModes::ULTRA_HDR, "Ultra HDR", BadgeKind::Feature),
    (CaptureModes::SCREENSHOT, "Screenshot", BadgeKind::Feature),
];

pub fn item_details(item: &MediaItem) -> ItemDetails {
    let facts = &item.facts;
    ItemDetails {
        captured_at: LocalDateTime(item.timeline_time().seconds()),
        badges: BADGES
            .iter()
            .filter(|(mode, _, _)| facts.modes.contains(*mode))
            .map(|(_, label, kind)| CaptureBadge {
                label: (*label).to_owned(),
                kind: *kind,
            })
            .collect(),
        camera: camera(facts.camera_make.as_deref(), facts.camera_model.as_deref()),
        f_number: facts.f_number,
        exposure_time: facts.exposure_time_seconds,
        iso: facts.iso,
        focal_length_35mm: facts.focal_length_35mm,
        place: facts.location.map(|location| {
            format!(
                "{:.4}° {}, {:.4}° {}",
                location.latitude.abs(),
                if location.latitude < 0.0 { 'S' } else { 'N' },
                location.longitude.abs(),
                if location.longitude < 0.0 { 'W' } else { 'E' },
            )
        }),
        // The library reads them apart: see `StoreSource::details`.
        place_name: None,
        tags: Vec::new(),
        pixel_size: item.pixel_size.map(|size| {
            if item.orientation.swaps_axes() {
                (size.height(), size.width())
            } else {
                (size.width(), size.height())
            }
        }),
        file_size: item.file_size,
        format: format_name(&item.mime_type),
    }
}

/// "Google Pixel 8", without repeating a make the model already names.
fn camera(make: Option<&str>, model: Option<&str>) -> Option<String> {
    match (make.map(str::trim), model.map(str::trim)) {
        (Some(make), Some(model)) if !model.to_lowercase().starts_with(&make.to_lowercase()) => {
            Some(format!("{make} {model}"))
        }
        (_, Some(model)) => Some(model.to_owned()),
        (Some(make), None) => Some(make.to_owned()),
        (None, None) => None,
    }
}

/// The short name of a file format, from its MIME type.
pub(crate) fn format_name(mime_type: &str) -> String {
    match mime_type {
        "image/jpeg" => "JPEG",
        "image/png" => "PNG",
        "image/tiff" => "TIFF",
        "image/heif" => "HEIF",
        "image/avif" => "AVIF",
        "image/webp" => "WebP",
        "image/gif" => "GIF",
        "image/bmp" => "BMP",
        "image/jxl" => "JPEG XL",
        "image/x-dcraw" => "Raw",
        "video/mp4" => "MP4",
        "video/quicktime" => "MOV",
        "video/x-matroska" => "MKV",
        "video/webm" => "WebM",
        other => {
            return other.rsplit('/').next().unwrap_or(other).to_uppercase();
        }
    }
    .to_owned()
}

#[cfg(test)]
mod tests {
    use glister_domain::{
        CaptureFacts, GeoPoint, LocalDateTime as DomainTime, Orientation, PixelSize, RelativePath,
    };

    use super::*;

    fn photo() -> MediaItem {
        MediaItem {
            kind: MediaKind::Photo,
            path: RelativePath::new("a.jpg").expect("path"),
            file_size: 3_400_000,
            mime_type: "image/jpeg".to_owned(),
            captured: None,
            imported_at_unix: 1_700_000_000,
            import_batch: 1_700_000_000,
            pixel_size: PixelSize::new(4080, 3072),
            orientation: Orientation::Rotate90,
            video_duration: None,
            favourite: false,
            hidden: false,
            trashed_at_unix: None,
            title: None,
            comment: None,
            event: None,
            facts: CaptureFacts {
                camera_make: Some("Google".to_owned()),
                camera_model: Some("Pixel 8".to_owned()),
                location: GeoPoint::new(48.85, -2.35),
                modes: CaptureModes::ULTRA_HDR.union(CaptureModes::MOTION_PHOTO),
                ..CaptureFacts::default()
            },
        }
    }

    #[test]
    fn the_card_shows_the_stored_facts() {
        let details = item_details(&photo());

        assert_eq!(
            details.captured_at,
            LocalDateTime(DomainTime::from_seconds(1_700_000_000).seconds())
        );
        assert_eq!(details.camera.as_deref(), Some("Google Pixel 8"));
        assert_eq!(details.pixel_size, Some((3072, 4080)));
        assert_eq!(details.place.as_deref(), Some("48.8500° N, 2.3500° W"));
        assert_eq!(details.format, "JPEG");
        let labels: Vec<&str> = details
            .badges
            .iter()
            .map(|badge| badge.label.as_str())
            .collect();
        assert_eq!(labels, ["Motion", "Ultra HDR"]);
    }

    #[test]
    fn a_model_naming_its_make_is_not_repeated() {
        assert_eq!(
            camera(Some("Canon"), Some("Canon PowerShot A70")).as_deref(),
            Some("Canon PowerShot A70")
        );
        assert_eq!(camera(Some("NIKON"), None).as_deref(), Some("NIKON"));
        assert_eq!(camera(None, None), None);
        assert_eq!(format_name("video/x-msvideo"), "X-MSVIDEO");
    }
}
