// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Face crops for the People views, made from the originals off the GTK
//! thread.
//!
//! A face crop is a square around the face, cut from the full-resolution
//! decode (the thumbnails' own decoder, [`glister_media::decode_photo`]) so
//! that small faces in group photos stay sharp, then kept in a cache of its
//! own (`$XDG_CACHE_HOME/glister/faces`), which "Delete all face data"
//! removes whole. A photo rotated in Glister or edited in Shotwell is cut
//! from the picture as shown ([`Edited`]), its box moved there on the
//! crop's thread, which reads the file's frames. A crop is keyed by the
//! face, its box and the photo's edits: a box that moves, or a photo
//! turned, gets a new crop.
//!
//! Requests are served in order by two threads; one nobody waits for any
//! more (its view went away) is skipped. A crop made from a request older
//! than the last [`CropEraser::erase`] is not cached: no face outlives
//! "Delete all face data" on disk.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};

use fast_image_resize as resize;
use glister_media::{
    Edited, Fractions, SourceFingerprint, Thumbnail, ThumbnailCache, ThumbnailError,
};

/// Rendering threads: decodes take tens of milliseconds each.
const THREADS: usize = 2;

/// A face crop's side, in pixels: a 128-pixel tile at scale 2.
pub const FACE_EDGE: u32 = 256;

/// How much wider than the face's box its crop is, so that the head and
/// some hair show.
const FACE_MARGIN: f32 = 1.6;

/// Part of the key of each crop of a photo shown edited or rotated: a new
/// value cuts them all again, once. 2: those of HEIF, AVIF and JPEG XL
/// photos were cut from the picture as their file shows it.
const EDITED_CROPS: u32 = 2;

/// The cache of face crops.
pub fn face_cache() -> ThumbnailCache {
    ThumbnailCache::new(gtk::glib::user_cache_dir().join("glister").join("faces"))
}

/// A part of a picture, as fractions of the picture as displayed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Region {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

struct Request {
    path: PathBuf,
    /// The crop's key in the cache.
    key: String,
    bounds: Region,
    /// The edits the photo is shown with.
    edited: Option<Arc<Edited>>,
    /// How many erasures preceded the request.
    erasures: u64,
    reply: async_channel::Sender<Option<Thumbnail>>,
}

#[derive(Default)]
struct Queue {
    requests: VecDeque<Request>,
    closed: bool,
}

struct Shared {
    queue: Mutex<Queue>,
    ready: Condvar,
    cache: ThumbnailCache,
    /// Erasures of the cache so far, read by the GTK thread without
    /// waiting.
    erasures: AtomicU64,
    /// Held by the crop threads while storing a crop, and by an erasure
    /// while it counts itself and deletes the cache.
    writing: Mutex<()>,
}

pub struct FaceCrops {
    shared: Arc<Shared>,
}

impl FaceCrops {
    pub fn new(cache: ThumbnailCache) -> Self {
        let shared = Arc::new(Shared {
            queue: Mutex::default(),
            ready: Condvar::new(),
            cache,
            erasures: AtomicU64::new(0),
            writing: Mutex::new(()),
        });
        for index in 0..THREADS {
            let shared = Arc::clone(&shared);
            std::thread::Builder::new()
                .name(format!("glister-face-crop-{index}"))
                .spawn(move || {
                    while let Some(request) = shared.next() {
                        let result = shared.render(&request);
                        let _ = request.reply.try_send(result);
                    }
                })
                .expect("spawn a face crop thread");
        }
        Self { shared }
    }

    /// The crop around the face in `bounds` (in the photo as its file
    /// shows it, where faces are stored) of the photo at `path`, as shown
    /// with `edited` when given; the reply comes on the returned channel,
    /// which drops it unread if dropped first.
    pub fn face(
        &self,
        path: PathBuf,
        face: u64,
        bounds: Region,
        edited: Option<Arc<Edited>>,
    ) -> async_channel::Receiver<Option<Thumbnail>> {
        let mut key = format!(
            "face-{face}-{:.5}-{:.5}-{:.5}-{:.5}",
            bounds.x, bounds.y, bounds.width, bounds.height
        );
        if let Some(edited) = &edited {
            key.push_str(&format!("-{:x}-{EDITED_CROPS}", edited.digest()));
        }
        self.request(path, key, bounds, edited)
    }

    /// A handle that erases the cache, for another thread.
    pub fn eraser(&self) -> CropEraser {
        CropEraser {
            shared: Arc::clone(&self.shared),
        }
    }

    fn request(
        &self,
        path: PathBuf,
        key: String,
        bounds: Region,
        edited: Option<Arc<Edited>>,
    ) -> async_channel::Receiver<Option<Thumbnail>> {
        let (reply, receiver) = async_channel::bounded(1);
        let erasures = self.shared.erasures.load(Ordering::SeqCst);
        self.shared
            .queue
            .lock()
            .expect("crop queue")
            .requests
            .push_back(Request {
                path,
                key,
                bounds,
                edited,
                erasures,
                reply,
            });
        self.shared.ready.notify_one();
        receiver
    }
}

impl Drop for FaceCrops {
    fn drop(&mut self) {
        let mut queue = self.shared.queue.lock().expect("crop queue");
        queue.closed = true;
        queue.requests.clear();
        self.shared.ready.notify_all();
    }
}

/// Erases the face crops' cache.
pub struct CropEraser {
    shared: Arc<Shared>,
}

impl CropEraser {
    /// Deletes every cached crop; those being made are not cached.
    pub fn erase(&self) -> Result<(), String> {
        // It guards no data: a crop thread that panicked leaves nothing
        // half done.
        let _writing = self
            .shared
            .writing
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.shared.erasures.fetch_add(1, Ordering::SeqCst);
        delete(&self.shared.cache)
    }
}

/// Deletes the cache of face crops, `cache`. The error says what was not
/// deleted, for the end of a sentence.
pub fn delete(cache: &ThumbnailCache) -> Result<(), String> {
    match std::fs::remove_dir_all(cache.root()) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(format!(
            "the face crops in {} could not be deleted ({error})",
            cache.root().display()
        )),
        _ => Ok(()),
    }
}

impl Shared {
    fn render(&self, request: &Request) -> Option<Thumbnail> {
        let fingerprint = SourceFingerprint::of(&request.path).ok()?;
        if let Some(cached) = self.cache.load(&request.key, fingerprint) {
            return Some(cached);
        }
        let crop = render(&request.path, request.bounds, request.edited.as_deref())?;
        let _writing = self.writing.lock().expect("crop writing");
        // A crop that cannot be cached is made again next time.
        if self.erasures.load(Ordering::SeqCst) == request.erasures {
            let _ = self.cache.store(&request.key, fingerprint, &crop);
        }
        Some(crop)
    }

    /// The next request someone still waits for; `None` once closed.
    fn next(&self) -> Option<Request> {
        let mut queue = self.queue.lock().expect("crop queue");
        loop {
            if queue.closed {
                return None;
            }
            while let Some(request) = queue.requests.pop_front() {
                if !request.reply.is_closed() {
                    return Some(request);
                }
            }
            queue = self.ready.wait(queue).expect("crop queue");
        }
    }
}

/// The square crop around the face in `bounds` of the photo at `path`,
/// as shown with `edited` when given and the face is still in it once
/// moved there; else as its file shows it.
fn render(path: &std::path::Path, bounds: Region, edited: Option<&Edited>) -> Option<Thumbnail> {
    let cancellable = gtk::gio::Cancellable::new();
    let shown = edited.and_then(|edited| {
        let moved = edited.face_frames(path)?.to_edited(Fractions {
            x: bounds.x,
            y: bounds.y,
            width: bounds.width,
            height: bounds.height,
        })?;
        let bounds = Region {
            x: moved.x,
            y: moved.y,
            width: moved.width,
            height: moved.height,
        };
        Some((edited, bounds))
    });
    let (decoded, bounds) = match shown {
        Some((edited, bounds)) => (edited.decode_copy(path, &cancellable, None), bounds),
        None => (glister_media::decode_photo(path, &cancellable), bounds),
    };
    let image = match decoded {
        Ok(image) => image,
        Err(ThumbnailError::Cancelled) => return None,
        Err(error) => {
            eprintln!("glister: cannot make a face crop: {error}");
            return None;
        }
    };
    let (left, top, side) = face_square(image.width, image.height, bounds);
    let edge = side.min(FACE_EDGE);
    Some(resample(&image, (left, top, side, side), edge, edge))
}

/// The square around a face, in pixels of a `width` by `height` picture:
/// left, top and side. It is [`FACE_MARGIN`] times the face's larger side,
/// centred on the face, and moved, then shrunk if need be, to stay inside
/// the picture.
fn face_square(width: u32, height: u32, bounds: Region) -> (u32, u32, u32) {
    let (width_f, height_f) = (width as f32, height as f32);
    let centre_x = (bounds.x + bounds.width / 2.0) * width_f;
    let centre_y = (bounds.y + bounds.height / 2.0) * height_f;
    let side = ((bounds.width * width_f).max(bounds.height * height_f) * FACE_MARGIN)
        .clamp(1.0, width_f.min(height_f));
    let left = (centre_x - side / 2.0).clamp(0.0, width_f - side);
    let top = (centre_y - side / 2.0).clamp(0.0, height_f - side);
    (left as u32, top as u32, (side as u32).max(1))
}

/// The part `(left, top, width, height)` of `image`, resized to `target_width`
/// by `target_height` with a Lanczos filter, as the thumbnails are.
fn resample(
    image: &Thumbnail,
    (left, top, width, height): (u32, u32, u32, u32),
    target_width: u32,
    target_height: u32,
) -> Thumbnail {
    let source = resize::images::ImageRef::new(
        image.width,
        image.height,
        &image.pixels,
        resize::PixelType::U8x3,
    )
    .expect("pixel buffer matches its dimensions");
    let mut target =
        resize::images::Image::new(target_width, target_height, resize::PixelType::U8x3);
    resize::Resizer::new()
        .resize(
            &source,
            &mut target,
            &resize::ResizeOptions::new()
                .crop(
                    f64::from(left),
                    f64::from(top),
                    f64::from(width),
                    f64::from(height),
                )
                .resize_alg(resize::ResizeAlg::Convolution(resize::FilterType::Lanczos3)),
        )
        .expect("same pixel type on both sides");
    Thumbnail {
        width: target_width,
        height: target_height,
        pixels: target.into_vec(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_face_square_stays_inside_the_picture() {
        let face = |x, y, width, height| Region {
            x,
            y,
            width,
            height,
        };
        // Centred, 1.6 times the face's larger side.
        assert_eq!(
            face_square(1000, 1000, face(0.45, 0.45, 0.1, 0.05)),
            (420, 395, 160)
        );
        // At the edge: moved inside.
        assert_eq!(
            face_square(1000, 500, face(0.0, 0.9, 0.1, 0.1)),
            (0, 340, 160)
        );
        // Larger than the picture allows: shrunk to its short side.
        assert_eq!(
            face_square(1000, 500, face(0.2, 0.0, 0.6, 1.0)),
            (250, 0, 500)
        );
    }

    #[test]
    fn a_crop_is_resized_from_its_part_of_the_picture() {
        // Black on the left, white from the fifth column: a crop from the
        // white, beyond the filter's reach of the black, is white.
        let image = Thumbnail {
            width: 32,
            height: 4,
            pixels: (0..128)
                .flat_map(|index| {
                    let value = if index % 32 < 4 { 0 } else { 255 };
                    [value; 3]
                })
                .collect(),
        };
        let right = resample(&image, (16, 0, 4, 4), 2, 2);
        assert_eq!((right.width, right.height), (2, 2));
        assert!(right.pixels.iter().all(|&value| value > 250));
    }

    #[test]
    fn a_crop_asked_for_before_an_erasure_is_not_cached() {
        use glister_media::{
            metadata::{CaptureModes, ImageFormat, Orientation, PhotoMetadata},
            synthetic,
        };
        let folder = tempfile::tempdir().expect("folder");
        let photo = folder.path().join("photo.jpg");
        let metadata = PhotoMetadata {
            format: ImageFormat::Jpeg,
            width: 64,
            height: 48,
            orientation: Orientation::Normal,
            captured: None,
            camera_make: None,
            camera_model: None,
            lens: None,
            f_number: None,
            exposure_time: None,
            iso: None,
            focal_length_mm: None,
            focal_length_35mm: None,
            gps: None,
            title: None,
            comment: None,
            image_description: None,
            capture_modes: CaptureModes::default(),
        };
        let jpeg = synthetic::jpeg(&vec![128; 64 * 48 * 3], 64, 48, &metadata, None).expect("jpeg");
        std::fs::write(&photo, jpeg).expect("write");
        let crops = FaceCrops::new(ThumbnailCache::new(folder.path().join("faces")));
        let shared = &crops.shared;
        let request = |face: u64| {
            let (reply, _) = async_channel::bounded(1);
            Request {
                path: photo.clone(),
                key: format!("face-{face}"),
                bounds: Region {
                    x: 0.25,
                    y: 0.25,
                    width: 0.5,
                    height: 0.5,
                },
                edited: None,
                erasures: shared.erasures.load(Ordering::SeqCst),
                reply,
            }
        };
        let fingerprint = SourceFingerprint::of(&photo).expect("fingerprint");

        let before = request(1);
        crops.eraser().erase().expect("erase");
        let after = request(2);

        assert!(shared.render(&before).is_some(), "still shown");
        assert!(
            shared.cache.load("face-1", fingerprint).is_none(),
            "not kept"
        );
        assert!(shared.render(&after).is_some());
        assert!(shared.cache.load("face-2", fingerprint).is_some());
    }

    #[test]
    fn a_photo_rotated_in_glister_gives_crops_turned_as_it_is_shown() {
        use glister_media::{
            metadata::{CaptureModes, ImageFormat, Orientation, PhotoMetadata},
            synthetic,
        };
        let folder = tempfile::tempdir().expect("folder");
        let photo = folder.path().join("photo.jpg");
        let metadata = PhotoMetadata {
            format: ImageFormat::Jpeg,
            width: 64,
            height: 48,
            orientation: Orientation::Normal,
            captured: None,
            camera_make: None,
            camera_model: None,
            lens: None,
            f_number: None,
            exposure_time: None,
            iso: None,
            focal_length_mm: None,
            focal_length_35mm: None,
            gps: None,
            title: None,
            comment: None,
            image_description: None,
            capture_modes: CaptureModes::default(),
        };
        // White above, black below.
        let pixels: Vec<u8> = (0..64 * 48)
            .flat_map(|index| [if index / 64 < 24 { 255 } else { 0 }; 3])
            .collect();
        let jpeg = synthetic::jpeg(&pixels, 64, 48, &metadata, None).expect("jpeg");
        std::fs::write(&photo, jpeg).expect("write");
        // Turned right: the white top is on the right, the picture 48 × 64.
        // The face, as stored, fills the file's middle columns.
        let turned = Edited::turned(Orientation::Rotate90);
        let whole = Region {
            x: 0.25,
            y: 0.0,
            width: 0.5,
            height: 1.0,
        };
        let crop = render(&photo, whole, Some(&turned)).expect("crop");
        let brightness = |x: u32| {
            let at = ((crop.height / 2) * crop.width + x) as usize * 3;
            crop.pixels[at]
        };
        assert!(brightness(2) < 40, "black on the left");
        assert!(brightness(crop.width - 3) > 215, "white on the right");
    }

    #[test]
    fn a_cache_that_cannot_be_deleted_is_reported() {
        let folder = tempfile::tempdir().expect("folder");
        // Not there: nothing to delete.
        assert_eq!(
            delete(&ThumbnailCache::new(folder.path().join("missing"))),
            Ok(())
        );
        // A file where the folder should be cannot be deleted as one.
        let root = folder.path().join("faces");
        std::fs::write(&root, b"").expect("write");
        let crops = FaceCrops::new(ThumbnailCache::new(root.clone()));
        let error = crops.eraser().erase().expect_err("reported");
        assert!(error.starts_with("the face crops in "), "{error}");
        assert!(root.exists());
    }
}
