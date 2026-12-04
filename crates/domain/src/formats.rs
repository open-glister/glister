// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The files Glister imports, known by their name's extension: the photo
//! formats its metadata reader and glycin read, and the video formats
//! GStreamer plays. Camera raw files are not among them yet.

use crate::MediaKind;

/// The kind and MIME type of a file whose name ends in `.extension` (in
/// any case), or `None` for a file Glister does not import.
pub fn media_format(extension: &str) -> Option<(MediaKind, &'static str)> {
    use MediaKind::{Photo, Video};
    Some(match extension.to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" | "jpe" => (Photo, "image/jpeg"),
        "png" => (Photo, "image/png"),
        "tif" | "tiff" => (Photo, "image/tiff"),
        "heic" | "heif" => (Photo, "image/heif"),
        "avif" => (Photo, "image/avif"),
        "webp" => (Photo, "image/webp"),
        "bmp" => (Photo, "image/bmp"),
        "gif" => (Photo, "image/gif"),
        "jxl" => (Photo, "image/jxl"),
        "mp4" | "m4v" => (Video, "video/mp4"),
        "mov" | "qt" => (Video, "video/quicktime"),
        "mkv" => (Video, "video/x-matroska"),
        "webm" => (Video, "video/webm"),
        "avi" => (Video, "video/x-msvideo"),
        "3gp" => (Video, "video/3gpp"),
        "mts" | "m2ts" => (Video, "video/mp2t"),
        "mpg" | "mpeg" => (Video, "video/mpeg"),
        "ogv" => (Video, "video/ogg"),
        "wmv" => (Video, "video/x-ms-wmv"),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions_are_read_in_any_case() {
        assert_eq!(media_format("JPG"), Some((MediaKind::Photo, "image/jpeg")));
        assert_eq!(
            media_format("Mov"),
            Some((MediaKind::Video, "video/quicktime"))
        );
        assert_eq!(media_format("heic"), Some((MediaKind::Photo, "image/heif")));
    }

    #[test]
    fn sidecars_raw_files_and_others_are_not_imported() {
        for extension in ["xmp", "cr2", "nef", "thm", "txt", ""] {
            assert_eq!(media_format(extension), None, "{extension}");
        }
    }
}
