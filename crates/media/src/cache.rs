// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The on-disk thumbnail cache.
//!
//! One JPEG per item at `<root>/v2/<2 hex>/<16 hex>.jpg`, named by a stable
//! 64-bit FNV-1a hash of the caller's item key. An `APP15` segment records
//! the key itself and the source fingerprint (size and modification time,
//! and the digest of the edits rendered, if any) the thumbnail was made
//! from; a lookup whose key or fingerprint differs is a miss, and the new
//! render replaces the file. One file per item means an edited original
//! never leaves an orphan behind.
//!
//! Writes go to a temporary file in the same directory, then are renamed
//! over the target, so readers see the old or the new thumbnail, never a
//! partial one. They are not fsynced: after a crash a damaged file fails to
//! parse or decode and is simply rendered again.

use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use crate::thumbnail::{self, Thumbnail, ThumbnailError};

/// Bump when the size, format or quality changes: older thumbnails are then
/// ignored (their directory can be deleted).
const LAYOUT_VERSION: &str = "v2";
const HEADER_SIGNATURE: &[u8] = b"GLISTER-THUMBNAIL\0";
/// A cached thumbnail is about 50 KB; anything far larger is not ours.
const MAX_CACHED_BYTES: u64 = 4 * 1024 * 1024;

/// What identifies one version of a source file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourceFingerprint {
    pub size: u64,
    /// Modification time in nanoseconds since the Unix epoch.
    pub mtime_ns: i64,
    /// The digest of the edits rendered over the file, if any
    /// ([`crate::Edited`]): edits made since give another one.
    pub edits: Option<u64>,
}

impl SourceFingerprint {
    pub fn of(path: &Path) -> io::Result<Self> {
        let metadata = fs::metadata(path)?;
        Ok(Self {
            size: metadata.len(),
            mtime_ns: metadata
                .mtime()
                .saturating_mul(1_000_000_000)
                .saturating_add(metadata.mtime_nsec()),
            edits: None,
        })
    }
}

/// What [`ThumbnailCache::write`] does to a thumbnail already there.
#[derive(Clone, Copy)]
enum Existing {
    Replace,
    /// Keeps it: the grid's, maybe made with the photo's edits, wins.
    Keep,
}

#[derive(Clone, Debug)]
pub struct ThumbnailCache {
    root: PathBuf,
}

impl ThumbnailCache {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    /// `$XDG_CACHE_HOME/glister/thumbnails` (`~/.cache/glister/thumbnails`).
    pub fn in_user_cache() -> Self {
        Self::new(
            gio::glib::user_cache_dir()
                .join("glister")
                .join("thumbnails"),
        )
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Where the thumbnail for `key` lives.
    pub fn path_for(&self, key: &str) -> PathBuf {
        let hash = format!("{:016x}", fnv1a64(key.as_bytes()));
        self.root
            .join(LAYOUT_VERSION)
            .join(&hash[..2])
            .join(format!("{hash}.jpg"))
    }

    /// The cached thumbnail for `key`, if it was made from exactly this
    /// version of the source.
    pub fn load(&self, key: &str, fingerprint: SourceFingerprint) -> Option<Thumbnail> {
        let path = self.path_for(key);
        let file = fs::File::open(path).ok()?;
        if file.metadata().ok()?.len() > MAX_CACHED_BYTES {
            return None;
        }
        let mut bytes = Vec::new();
        io::Read::read_to_end(&mut io::Read::take(file, MAX_CACHED_BYTES), &mut bytes).ok()?;
        // Our encoder always ends with EOI: without it the file was cut short
        // (a crash before the data reached the disk) and would decode grey.
        if !bytes.ends_with(&[0xFF, 0xD9]) || read_header(&bytes)? != header(key, fingerprint) {
            return None;
        }
        thumbnail::decode(&bytes)
    }

    /// Atomically writes (or replaces) the thumbnail for `key`.
    pub fn store(
        &self,
        key: &str,
        fingerprint: SourceFingerprint,
        image: &Thumbnail,
    ) -> Result<(), ThumbnailError> {
        let jpeg = thumbnail::encode(image, header(key, fingerprint))?;
        self.write(key, &jpeg, Existing::Replace)
    }

    /// Writes `jpeg` as the thumbnail for `key`, through a temporary file
    /// renamed into place.
    fn write(&self, key: &str, jpeg: &[u8], existing: Existing) -> Result<(), ThumbnailError> {
        let path = self.path_for(key);
        let directory = path.parent().expect("cache paths have a parent");
        fs::create_dir_all(directory)?;
        let mut temporary = tempfile::Builder::new()
            .prefix(".tmp-")
            .tempfile_in(directory)?;
        temporary.write_all(jpeg)?;
        match existing {
            Existing::Replace => temporary.persist(&path).map(drop),
            Existing::Keep => match temporary.persist_noclobber(&path) {
                Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
                other => other.map(drop),
            },
        }
        .map_err(|error| error.error.into())
    }

    /// The picture at `path`, upright and unedited, at the cached size, for
    /// the background jobs that look at a reduced copy (Duplicates'
    /// signatures, tags' themes): its thumbnail cached under `key` when it
    /// was made from this version of the file, else one rendered now.
    ///
    /// `None` for a JPEG, which decodes in process at a reduced DCT scale
    /// as fast as this would read the cache. Anything else (a HEIC, a PNG)
    /// decodes at full size however small the copy asked: once per photo
    /// for the grid and these jobs together, not once each.
    ///
    /// A rendered copy is cached only when `key` has no thumbnail at all,
    /// even one written meanwhile: one made with the photo's edits shares
    /// the file, and is left alone.
    pub fn unedited_picture(
        &self,
        key: &str,
        path: &Path,
        cancellable: &gio::Cancellable,
    ) -> Result<Option<Thumbnail>, ThumbnailError> {
        let mut head = [0; 3];
        if io::Read::read_exact(&mut fs::File::open(path)?, &mut head).is_ok()
            && crate::jpeg::is_jpeg(&head)
        {
            return Ok(None);
        }
        let fingerprint = SourceFingerprint::of(path)?;
        if let Some(image) = self.load(key, fingerprint) {
            return Ok(Some(image));
        }
        let rendered = thumbnail::render_photo(path, cancellable)?;
        // Read back through the cache's JPEG, as a later call would read
        // it: two copies of one picture never differ by which call
        // rendered it.
        let jpeg = thumbnail::encode(&rendered, header(key, fingerprint))?;
        let image = thumbnail::decode(&jpeg).unwrap_or(rendered);
        // A failed store (disk full, read-only cache) only costs the grid
        // its own render later.
        let _ = self.write(key, &jpeg, Existing::Keep);
        Ok(Some(image))
    }

    /// Forgets `key` (its item left the library).
    pub fn remove(&self, key: &str) -> io::Result<()> {
        match fs::remove_file(self.path_for(key)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            other => other,
        }
    }
}

/// FNV-1a, 64 bits: stable forever, unlike the standard library's hasher.
/// Collisions only cost a re-render, because the key is stored and checked.
fn fnv1a64(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xCBF2_9CE4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01B3)
    })
}

/// `APP15` payload: signature, size, mtime, key, then, for a render with
/// edits only, a NUL and their digest (so that the thumbnails made before
/// edits were rendered stay valid).
fn header(key: &str, fingerprint: SourceFingerprint) -> Vec<u8> {
    let mut header = Vec::with_capacity(HEADER_SIGNATURE.len() + 25 + key.len());
    header.extend_from_slice(HEADER_SIGNATURE);
    header.extend_from_slice(&fingerprint.size.to_be_bytes());
    header.extend_from_slice(&fingerprint.mtime_ns.to_be_bytes());
    header.extend_from_slice(key.as_bytes());
    if let Some(edits) = fingerprint.edits {
        header.push(0);
        header.extend_from_slice(&edits.to_be_bytes());
    }
    header
}

/// The `APP15` payload of a cached thumbnail, found before its scan data.
fn read_header(jpeg: &[u8]) -> Option<Vec<u8>> {
    let mut at = 2;
    if jpeg.get(..2)? != [0xFF, 0xD8] {
        return None;
    }
    loop {
        let marker = *jpeg.get(at + 1)?;
        if *jpeg.get(at)? != 0xFF || marker == 0xDA {
            return None;
        }
        let length = usize::from(u16::from_be_bytes([*jpeg.get(at + 2)?, *jpeg.get(at + 3)?]));
        let payload = jpeg.get(at + 4..at + 2 + length)?;
        if marker == 0xEF && payload.starts_with(HEADER_SIGNATURE) {
            return Some(payload.to_vec());
        }
        at += 2 + length;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FINGERPRINT: SourceFingerprint = SourceFingerprint {
        size: 1234,
        mtime_ns: 1_700_000_000_123_456_789,
        edits: None,
    };

    fn image() -> Thumbnail {
        Thumbnail {
            width: 32,
            height: 24,
            pixels: (0..32 * 24 * 3).map(|index| (index % 251) as u8).collect(),
        }
    }

    fn files(directory: &Path) -> Vec<PathBuf> {
        let mut found = Vec::new();
        for entry in fs::read_dir(directory).expect("read dir").flatten() {
            if entry.path().is_dir() {
                found.extend(files(&entry.path()));
            } else {
                found.push(entry.path());
            }
        }
        found
    }

    #[test]
    fn keyed_by_item_and_fingerprint() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cache = ThumbnailCache::new(dir.path().to_path_buf());
        cache.store("item-1", FINGERPRINT, &image()).expect("store");

        let loaded = cache.load("item-1", FINGERPRINT).expect("hit");
        assert_eq!((loaded.width, loaded.height), (32, 24));
        assert!(cache.load("item-2", FINGERPRINT).is_none());
        // An edited source (new size or mtime) invalidates the thumbnail.
        let resized = SourceFingerprint {
            size: 1235,
            ..FINGERPRINT
        };
        let touched = SourceFingerprint {
            mtime_ns: FINGERPRINT.mtime_ns + 1,
            ..FINGERPRINT
        };
        assert!(cache.load("item-1", resized).is_none());
        assert!(cache.load("item-1", touched).is_none());
        // So do edits rendered over it, or other edits.
        let edited = SourceFingerprint {
            edits: Some(7),
            ..FINGERPRINT
        };
        assert!(cache.load("item-1", edited).is_none());
        cache.store("item-1", edited, &image()).expect("store");
        assert!(cache.load("item-1", edited).is_some());
        assert!(cache.load("item-1", FINGERPRINT).is_none());
        let edited_again = SourceFingerprint {
            edits: Some(8),
            ..FINGERPRINT
        };
        assert!(cache.load("item-1", edited_again).is_none());

        // The new render replaces the old file in place.
        cache.store("item-1", touched, &image()).expect("store");
        assert!(cache.load("item-1", touched).is_some());
        assert!(cache.load("item-1", FINGERPRINT).is_none());
        assert_eq!(files(dir.path()), [cache.path_for("item-1")]);

        cache.remove("item-1").expect("remove");
        cache.remove("item-1").expect("removing twice is fine");
        assert!(cache.load("item-1", touched).is_none());
    }

    #[test]
    fn an_unedited_picture_is_read_from_the_cache_or_cached() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cache = ThumbnailCache::new(dir.path().join("cache"));
        let samples = crate::synthetic::format_samples().expect("samples");
        let write = |extension: &str| {
            let sample = samples
                .iter()
                .find(|sample| sample.extension == extension)
                .expect(extension);
            let path = dir.path().join(format!("photo.{extension}"));
            fs::write(&path, &sample.bytes).expect("write");
            path
        };
        let cancellable = gio::Cancellable::new();
        let picture = |key: &str, path: &Path| {
            cache
                .unedited_picture(key, path, &cancellable)
                .expect("picture")
        };

        // A JPEG decodes faster in process: nothing read, nothing cached.
        assert!(picture("jpeg", &write("jpg")).is_none());
        assert!(!cache.path_for("jpeg").exists());

        // A HEIC is rendered upright, cached, then read from the cache.
        let heic = write("heic");
        let rendered = picture("heic", &heic).expect("rendered");
        assert_eq!((rendered.width, rendered.height), (64, 128));
        let fingerprint = SourceFingerprint::of(&heic).expect("fingerprint");
        // The same pixels as the cache gives back.
        assert_eq!(cache.load("heic", fingerprint), Some(rendered));
        let marked = Thumbnail {
            width: 4,
            height: 4,
            pixels: vec![9; 48],
        };
        cache.store("heic", fingerprint, &marked).expect("store");
        assert_eq!(
            picture("heic", &heic),
            Some(cache.load("heic", fingerprint).expect("hit"))
        );

        // A thumbnail made with the photo's edits is left in place.
        let edited = SourceFingerprint {
            edits: Some(7),
            ..fingerprint
        };
        cache.store("edited", edited, &marked).expect("store");
        let unedited = picture("edited", &heic).expect("rendered");
        assert_eq!((unedited.width, unedited.height), (64, 128));
        assert!(cache.load("edited", edited).is_some());
        assert!(cache.load("edited", fingerprint).is_none());
    }

    #[test]
    fn a_stored_thumbnail_reads_back_as_written() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cache = ThumbnailCache::new(dir.path().to_owned());
        // A smooth gradient, which JPEG keeps within a few levels.
        let (width, height) = (64u32, 48u32);
        let pixels: Vec<u8> = (0..height)
            .flat_map(|y| (0..width).flat_map(move |x| [x as u8 * 3, y as u8 * 4, 128]))
            .collect();
        let image = Thumbnail {
            width,
            height,
            pixels,
        };

        cache.store("photo", FINGERPRINT, &image).expect("store");
        let read = cache.load("photo", FINGERPRINT).expect("cached");

        assert_eq!((read.width, read.height), (width, height));
        let worst = image
            .pixels
            .iter()
            .zip(&read.pixels)
            .map(|(a, b)| a.abs_diff(*b))
            .max();
        assert!(worst <= Some(12), "off by {worst:?}");
    }

    #[test]
    fn a_file_under_another_key_is_a_miss() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cache = ThumbnailCache::new(dir.path().to_path_buf());
        cache.store("a", FINGERPRINT, &image()).expect("store");
        // As if "b" hashed to the same name: the stored key tells them apart.
        let target = cache.path_for("b");
        fs::create_dir_all(target.parent().expect("parent")).expect("mkdir");
        fs::rename(cache.path_for("a"), &target).expect("rename");
        assert!(cache.load("b", FINGERPRINT).is_none());
    }

    #[test]
    fn writes_are_atomic_and_damage_is_a_miss() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cache = ThumbnailCache::new(dir.path().to_path_buf());
        let path = cache.path_for("item");
        // A temporary file left by a crash does not disturb anything.
        fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        let stale = path.with_file_name(".tmp-crashed");
        fs::write(&stale, b"partial").expect("write");

        cache.store("item", FINGERPRINT, &image()).expect("store");
        let mut names = files(dir.path());
        names.sort();
        let mut expected = vec![path.clone(), stale];
        expected.sort();
        assert_eq!(names, expected, "only the target and the old leftover");

        // A truncated thumbnail (power loss without fsync) is a miss.
        let bytes = fs::read(&path).expect("read");
        fs::write(&path, &bytes[..bytes.len() / 2]).expect("truncate");
        assert!(cache.load("item", FINGERPRINT).is_none());
        fs::write(&path, b"").expect("empty");
        assert!(cache.load("item", FINGERPRINT).is_none());
    }

    #[test]
    fn hash_is_stable() {
        // FNV-1a test vectors: file names must never change between builds.
        assert_eq!(fnv1a64(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a64(b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fnv1a64(b"foobar"), 0x8594_4171_f739_67e8);
    }
}
