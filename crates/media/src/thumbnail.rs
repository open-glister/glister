// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Thumbnails: decode an original, orient it, downscale it, encode the
//! cached copy, and read cached copies back.
//!
//! # Size and format (measured 2026-12-03)
//!
//! One cached size per item: **448 px on the short edge** (long edge capped
//! at 4× that, for panoramas), **JPEG quality 75, 4:2:0, standard Huffman
//! tables**. Never upscaled. (With optimised tables, `jpeg-encoder` writes
//! one scan per component, which `zune-jpeg` 0.5 decodes as black: the
//! sizes below were measured with them, and are a few percent smaller.)
//!
//! Display need: grid tiles are 80 to 400 logical px tall at scale 1 or 2,
//! i.e. 80 to 800 physical px. A tile needs the thumbnail's short edge to
//! cover it (Square crops to it, Mosaic rows set the height, Whole fits the
//! long edge). Budget: 1.5 to 3 GB for 50,000 photos, so 30 to 60 KB each.
//!
//! Bytes per thumbnail, measured on the 24 Kodak PC suite photographs
//! (natural content; the synthetic library compresses far better and would
//! flatter every format), 3:2 aspect:
//!
//! | short edge | JPEG q75 | JPEG q80 | WebP q75 | AVIF q50 |
//! |-----------:|---------:|---------:|---------:|---------:|
//! |     256 px |  18.9 KB |  21.7 KB |  14.9 KB |        — |
//! |     384 px |  39.4 KB |  45.3 KB |  30.2 KB |  17.9 KB |
//! |     448 px |  51.6 KB |  59.4 KB |  38.7 KB |        — |
//! |     512 px |  66.0 KB |  76.2 KB |  49.1 KB |  29.4 KB |
//!
//! Decoding one 448 px thumbnail in process: JPEG (`zune-jpeg`) 0.31 ms,
//! WebP (`image-webp`, the pure-Rust decoder) 5.0 ms; through one ImageMagick
//! harness, WebP (libwebp) costs 2.7× JPEG and AVIF (dav1d) 4.8×. JPEG wins:
//! a full screen of the smallest tiles (about 800) decodes in about 0.25 s
//! of CPU, and WebP's 25 % saving does not pay for a 3 to 16× slower read.
//! AVIF also encodes about 30× slower.
//!
//! 448 px at q75 costs 51.6 KB, so **2.6 GB for 50,000 photos**, inside the
//! budget; 512 px would cost 3.3 GB. It covers every tile size at scale 1
//! and tiles up to 224 logical px at scale 2; larger HiDPI tiles are
//! upscaled by up to 1.8×. Covering 800 px tiles would need about 190 KB per
//! item (9.5 GB): out of budget, so a larger on-demand tier is left for when
//! the viewer needs one. Reads are downscaled to the tile size requested,
//! so small tiles never upload 448 px textures (800 tiles × 1 MB of RGBA
//! would exhaust a small iGPU heap).

use std::borrow::Cow;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use fast_image_resize as resize;
use gio::prelude::CancellableExt;
use glycin::{ColorState, Loader, MainContextSelector, MemoryFormat, MemoryFormatSelection};
use jpeg_encoder::{ColorType, Encoder};
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::DecoderOptions;

use crate::jpeg;

/// Short edge of every cached thumbnail, in pixels.
pub const THUMBNAIL_SHORT_EDGE: u32 = 448;
/// Panoramas keep at most this many short edges of width.
const MAX_ASPECT: u32 = 4;
const JPEG_QUALITY: u8 = 75;
/// Transparent pixels are flattened onto this neutral grey, readable on
/// both light and dark themes.
const BACKDROP: u8 = 0x80;

/// RGB8 pixels, rows packed (`stride == width * 3`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thumbnail {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// A thumbnail as the pool hands it out: RGBX8, each RGB8 pixel followed
/// by an unused byte, rows packed (`stride == width * 4`). GPUs sample
/// four-byte pixels but not three-byte ones, so the pool's workers pad them
/// rather than the UI thread or the GPU renderer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaddedThumbnail {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl From<Thumbnail> for PaddedThumbnail {
    fn from(image: Thumbnail) -> Self {
        let mut pixels = Vec::with_capacity(image.pixels.len() / 3 * 4);
        for pixel in image.pixels.chunks_exact(3) {
            pixels.extend_from_slice(&[pixel[0], pixel[1], pixel[2], u8::MAX]);
        }
        Self {
            width: image.width,
            height: image.height,
            pixels,
        }
    }
}

#[derive(Debug)]
pub enum ThumbnailError {
    Io(std::io::Error),
    /// The original could not be decoded (glycin or GStreamer message).
    Decode(String),
    Cancelled,
}

impl std::fmt::Display for ThumbnailError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(f, "cannot read file: {error}"),
            Self::Decode(message) => write!(f, "cannot decode: {message}"),
            Self::Cancelled => f.write_str("cancelled"),
        }
    }
}

impl std::error::Error for ThumbnailError {}

impl From<std::io::Error> for ThumbnailError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

/// Scales `(width, height)` so the short edge is at most `short_edge` and
/// the long edge at most `MAX_ASPECT` short edges. Never upscales.
pub fn fit(width: u32, height: u32, short_edge: u32) -> (u32, u32) {
    let (short, long) = (width.min(height).max(1), width.max(height).max(1));
    let scale = (f64::from(short_edge) / f64::from(short))
        .min(f64::from(short_edge * MAX_ASPECT) / f64::from(long))
        .min(1.0);
    scaled(width, height, scale)
}

/// Scales `(width, height)` so the long edge is at most `long_edge`.
/// Never upscales.
pub fn fit_long_edge(width: u32, height: u32, long_edge: u32) -> (u32, u32) {
    let long = width.max(height).max(1);
    let scale = (f64::from(long_edge) / f64::from(long)).min(1.0);
    scaled(width, height, scale)
}

fn scaled(width: u32, height: u32, scale: f64) -> (u32, u32) {
    let side = |side: u32| ((f64::from(side) * scale).round() as u32).max(1);
    (side(width), side(height))
}

/// The size a decode is resampled to, from the original's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fit {
    /// A cached thumbnail: [`fit`] to this short edge.
    ShortEdge(u32),
    /// An exported copy: [`fit_long_edge`] to this long edge.
    LongEdge(u32),
}

impl Fit {
    pub(crate) fn size(self, width: u32, height: u32) -> (u32, u32) {
        match self {
            Fit::ShortEdge(edge) => fit(width, height, edge),
            Fit::LongEdge(edge) => fit_long_edge(width, height, edge),
        }
    }
}

/// Decodes an original, oriented and in sRGB, at the cached thumbnail size.
pub(crate) fn render_photo(
    path: &Path,
    cancellable: &gio::Cancellable,
) -> Result<Thumbnail, ThumbnailError> {
    decode_original(
        path,
        cancellable,
        Some(Fit::ShortEdge(THUMBNAIL_SHORT_EDGE)),
    )
}

/// Decodes an untrusted original at full size, applies its orientation and
/// converts it to sRGB. The result uses the thumbnails' packed RGB8 buffer;
/// transparent pixels are flattened onto the same neutral grey.
pub fn decode_photo(
    path: &Path,
    cancellable: &gio::Cancellable,
) -> Result<Thumbnail, ThumbnailError> {
    decode_original(path, cancellable, None)
}

/// Decodes an untrusted original as [`decode_photo`] does, in a glycin
/// sandbox, reduced to about `short_edge` pixels on its short side
/// ([`fit`]), never enlarged. The in-process JPEG fast path is for grid
/// thumbnails only.
pub fn decode_photo_reduced(
    path: &Path,
    cancellable: &gio::Cancellable,
    short_edge: u32,
) -> Result<Thumbnail, ThumbnailError> {
    if cancellable.is_cancelled() {
        return Err(ThumbnailError::Cancelled);
    }
    decode_in_sandbox(path, cancellable, Some(Fit::ShortEdge(short_edge)))
}

/// The thumbnail a JPEG's EXIF block holds, from `head`, the first bytes
/// of its file: shown as the picture is, about `short_edge` pixels on its
/// short side ([`fit`]). What a phone's photos show before they are
/// imported, without reading them whole. Decoded in process, as the grid's
/// JPEG thumbnails are; `None` if there is none or it does not decode.
pub fn decode_exif_thumbnail(head: &[u8], short_edge: u32) -> Option<Thumbnail> {
    let (thumbnail, orientation) = crate::metadata::exif_thumbnail(head)?;
    jpeg::decode_shown(&thumbnail, Fit::ShortEdge(short_edge), Some(orientation))
}

/// An original's displayed pixels, resampled as `fit` says when given,
/// else at full size. Resampled JPEGs decode in process when the [`jpeg`]
/// fast path accepts them; everything else in a glycin sandbox.
pub(crate) fn decode_original(
    path: &Path,
    cancellable: &gio::Cancellable,
    fit: Option<Fit>,
) -> Result<Thumbnail, ThumbnailError> {
    if cancellable.is_cancelled() {
        return Err(ThumbnailError::Cancelled);
    }
    if let Some(fit) = fit
        && let Some(bytes) = read_if_jpeg(path)?
        && let Some(image) = jpeg::decode(&bytes, fit)
    {
        return Ok(image);
    }
    decode_in_sandbox(path, cancellable, fit)
}

/// [`decode_original`] through glycin only: the reference for the fast path.
pub(crate) fn decode_in_sandbox(
    path: &Path,
    cancellable: &gio::Cancellable,
    fit: Option<Fit>,
) -> Result<Thumbnail, ThumbnailError> {
    let frame = decode_frame(path, cancellable, fit, PACKED_FORMATS, true)?;
    let (width, height) = (frame.width(), frame.height());
    let rgb = packed_rgb(&frame)?;
    Ok(match fit {
        Some(fit) => {
            let (target_width, target_height) = fit.size(width, height);
            resample(&rgb, width, height, target_width, target_height)
        }
        None => Thumbnail {
            width,
            height,
            pixels: rgb.into_owned(),
        },
    })
}

/// An original's stored pixels at full size, in sRGB, without its
/// orientation: what a photo's edits apply to ([`crate::Edited`]).
pub(crate) fn decode_stored(
    path: &Path,
    cancellable: &gio::Cancellable,
) -> Result<Thumbnail, ThumbnailError> {
    let frame = decode_frame(path, cancellable, None, PACKED_FORMATS, false)?;
    Ok(Thumbnail {
        width: frame.width(),
        height: frame.height(),
        pixels: packed_rgb(&frame)?.into_owned(),
    })
}

/// The whole file when it starts like a JPEG and is at most
/// [`jpeg::MAX_BYTES`]; `None` after reading only its first bytes otherwise.
pub(crate) fn read_if_jpeg(path: &Path) -> Result<Option<Vec<u8>>, ThumbnailError> {
    let mut file = std::fs::File::open(path)?;
    let mut head = [0; 3];
    if file.read_exact(&mut head).is_err() || !jpeg::is_jpeg(&head) {
        return Ok(None);
    }
    let mut bytes = head.to_vec();
    // One byte past the limit tells an oversized file, even a growing one.
    file.take(jpeg::MAX_BYTES + 1 - 3).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > jpeg::MAX_BYTES {
        return Ok(None);
    }
    Ok(Some(bytes))
}

/// How a [`Picture`]'s pixels are laid out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PictureFormat {
    /// Red, green and blue, one byte each.
    Rgb8,
    /// Red, green, blue and alpha, one byte each, colours premultiplied by
    /// alpha.
    Rgba8Premultiplied,
}

/// An original decoded at full size for display: rows of `stride` bytes
/// in `format`, in sRGB, in the memory the decoder filled, never copied
/// (unless edits were rendered over it or its colours converted to sRGB).
#[derive(Clone, Debug)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub format: PictureFormat,
    pub bytes: gio::glib::Bytes,
}

/// The formats the thumbnails' packing reads.
const PACKED_FORMATS: MemoryFormatSelection =
    MemoryFormatSelection::R8g8b8.union(MemoryFormatSelection::R8g8b8a8);

/// Decodes an untrusted original in a glycin sandbox at full size, for
/// display, applies its orientation and converts it to sRGB. Pictures with
/// transparency keep it; the buffer is the decoder's own when it already
/// was sRGB.
pub fn decode_picture(
    path: &Path,
    cancellable: &gio::Cancellable,
) -> Result<Picture, ThumbnailError> {
    let frame = decode_frame(
        path,
        cancellable,
        None,
        MemoryFormatSelection::R8g8b8.union(MemoryFormatSelection::R8g8b8a8Premultiplied),
        true,
    )?;
    let format = match frame.memory_format() {
        MemoryFormat::R8g8b8 => PictureFormat::Rgb8,
        MemoryFormat::R8g8b8a8Premultiplied => PictureFormat::Rgba8Premultiplied,
        other => {
            return Err(ThumbnailError::Decode(format!(
                "unexpected memory format {other:?}"
            )));
        }
    };
    let bytes = match srgb_rows(&frame) {
        Cow::Borrowed(_) => frame.buf_bytes(),
        Cow::Owned(rows) => gio::glib::Bytes::from_owned(rows),
    };
    Ok(Picture {
        width: frame.width(),
        height: frame.height(),
        stride: frame.stride(),
        format,
        bytes,
    })
}

/// A 1 × 1 grey PNG, what [`start_decoders`] decodes.
const WARM_UP_PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53,
    0xde, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x68, 0x68, 0x68, 0x00,
    0x00, 0x03, 0x04, 0x01, 0x81, 0x4b, 0xd3, 0xd2, 0x10, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e,
    0x44, 0xae, 0x42, 0x60, 0x82,
];

/// Starts glycin from the calling thread, which must run at normal
/// priority, before any other thread can use it. Takes microseconds.
///
/// Glycin runs every load on a thread of its own, created by the first
/// load in the process, and spawns its sandboxed loaders from there: they
/// inherit that thread's scheduling class. Were the first load one of the
/// background jobs', which run at idle priority, every loader would run
/// idle for the rest of the session, the grid's thumbnails included, and
/// get the processor only when nothing else wants it. A load's first step
/// creates that thread, before it waits for anything: this takes that step
/// for a tiny picture and drops the rest.
pub fn start_decoders() {
    let mut loader = Loader::new_vec(WARM_UP_PNG.to_vec());
    loader.main_context_selector(MainContextSelector::Managed);
    let _ = futures_lite::future::block_on(futures_lite::future::poll_once(loader.load()));
}

/// The frame of an untrusted original, decoded in a glycin sandbox, in one
/// of `formats`, `upright` (oriented) or as stored. `fit` is a size hint
/// some loaders honour (SVG, some HEIF); most decode full size anyway. Its
/// colours are sRGB once read through [`srgb_rows`].
fn decode_frame(
    path: &Path,
    cancellable: &gio::Cancellable,
    fit: Option<Fit>,
    formats: MemoryFormatSelection,
    upright: bool,
) -> Result<glycin::Frame, ThumbnailError> {
    let mut loader = Loader::new(gio::File::for_path(path));
    loader
        .apply_transformations(upright)
        // Glycin's own loop thread; the default would pick the GTK main
        // context once the application runs one.
        .main_context_selector(MainContextSelector::Managed)
        .accepted_memory_formats(formats)
        .cancellable(cancellable.clone());
    let decode = async {
        let mut image = loader.load().await?;
        let mut request = glycin::FrameRequest::new();
        if let Some(fit) = fit {
            let details = image.details();
            let (width, height) = fit.size(details.width(), details.height());
            request = request.scale(width, height);
        }
        image.specific_frame(request).await
    };
    futures_lite::future::block_on(decode).map_err(|error| {
        if cancellable.is_cancelled() {
            ThumbnailError::Cancelled
        } else {
            ThumbnailError::Decode(error.to_string())
        }
    })
}

/// The frame's pixels in sRGB as packed RGB8 rows, borrowed when already
/// both.
fn packed_rgb(frame: &glycin::Frame) -> Result<Cow<'_, [u8]>, ThumbnailError> {
    let (width, height) = (frame.width(), frame.height());
    let (stride, row_bytes) = (frame.stride() as usize, width as usize * 3);
    let rows = srgb_rows(frame);
    let packed_bytes = row_bytes * height as usize;
    Ok(match frame.memory_format() {
        MemoryFormat::R8g8b8 if stride == row_bytes => match rows {
            Cow::Borrowed(rows) => Cow::Borrowed(&rows[..packed_bytes]),
            Cow::Owned(mut rows) => {
                rows.truncate(packed_bytes);
                Cow::Owned(rows)
            }
        },
        MemoryFormat::R8g8b8 => Cow::Owned(
            rows.chunks(stride)
                .take(height as usize)
                .flat_map(|row| &row[..row_bytes])
                .copied()
                .collect(),
        ),
        MemoryFormat::R8g8b8a8 => Cow::Owned(flatten_alpha(&rows, width as usize, stride, height)),
        other => {
            return Err(ThumbnailError::Decode(format!(
                "unexpected memory format {other:?}"
            )));
        }
    })
}

/// The frame's rows, `stride` bytes apart, in sRGB: the decoder's own
/// memory when they already are, else a converted copy.
///
/// Glycin converts the colours an ICC profile states to sRGB, but hands
/// over those CICP states (AVIF, HEIF, JPEG XL, a PNG's `cICP`) as
/// decoded, in Display P3 or linear light for example. They are converted
/// here with `moxcms`, as glycin and the [`jpeg`] fast path convert ICC
/// profiles.
fn srgb_rows(frame: &glycin::Frame) -> Cow<'_, [u8]> {
    let buffer = frame.buf_slice();
    let (layout, premultiplied) = match frame.memory_format() {
        MemoryFormat::R8g8b8 => (moxcms::Layout::Rgb, false),
        MemoryFormat::R8g8b8a8 => (moxcms::Layout::Rgba, false),
        MemoryFormat::R8g8b8a8Premultiplied => (moxcms::Layout::Rgba, true),
        // Not asked for: the callers refuse it.
        _ => return Cow::Borrowed(buffer),
    };
    let Some(transform) = srgb_transform(frame.color_state(), layout) else {
        return Cow::Borrowed(buffer);
    };
    let row_bytes = frame.width() as usize * layout.channels();
    let mut rows = buffer.to_vec();
    for row in rows
        .chunks_mut(frame.stride() as usize)
        .take(frame.height() as usize)
    {
        let row = &mut row[..row_bytes];
        // Colours convert apart from their coverage.
        if premultiplied {
            unpremultiply(row);
        }
        // Fails only on a row that is not whole pixels.
        let _ = transform.transform(row);
        if premultiplied {
            premultiply(row);
        }
    }
    Cow::Owned(rows)
}

/// What converts 8-bit `layout` pixels in colour `state` to sRGB; `None`
/// when they already are sRGB, and when they are left as decoded, read as
/// sRGB: unspecified colours, and HDR signals (PQ, HLG). `moxcms` maps an
/// HDR signal's peak (10,000 cd/m² for PQ) to sRGB's white, so a picture's
/// white (203 cd/m²) would come out far too dark; showing them in sRGB
/// takes a mapping of that white to sRGB's, which this does not do.
fn srgb_transform(
    state: &ColorState,
    layout: moxcms::Layout,
) -> Option<Arc<dyn moxcms::InPlaceTransformExecutor<u8> + Send + Sync>> {
    use moxcms::{CicpColorPrimaries as Primaries, TransferCharacteristics as Transfer};
    // Glycin has converted the colours of an ICC profile.
    let ColorState::Cicp(cicp) = state else {
        return None;
    };
    let [primaries, transfer, ..] = cicp.to_bytes();
    let primaries = Primaries::try_from(primaries).ok()?;
    let transfer = Transfer::try_from(transfer).ok()?;
    if (primaries, transfer) == (Primaries::Bt709, Transfer::Srgb)
        || matches!(primaries, Primaries::Reserved | Primaries::Unspecified)
        || matches!(
            transfer,
            Transfer::Reserved | Transfer::Unspecified | Transfer::Smpte2084 | Transfer::Hlg
        )
    {
        return None;
    }
    moxcms::ColorProfile::new_from_cicp(moxcms::CicpProfile {
        color_primaries: primaries,
        transfer_characteristics: transfer,
        // The loader hands over RGB, its matrix and range already undone.
        matrix_coefficients: moxcms::MatrixCoefficients::Identity,
        full_range: true,
    })
    .create_in_place_transform_8bit(
        layout,
        &moxcms::ColorProfile::new_srgb(),
        moxcms::TransformOptions::default(),
    )
    .ok()
}

/// Premultiplied RGBA8 pixels to straight alpha, in place.
fn unpremultiply(row: &mut [u8]) {
    for pixel in row.chunks_exact_mut(4) {
        let alpha = u16::from(pixel[3]);
        for channel in &mut pixel[..3] {
            if let Some(straight) = (u16::from(*channel) * 255 + alpha / 2).checked_div(alpha) {
                *channel = straight.min(255) as u8;
            }
        }
    }
}

/// Straight RGBA8 pixels to premultiplied alpha, in place.
fn premultiply(row: &mut [u8]) {
    for pixel in row.chunks_exact_mut(4) {
        let alpha = u16::from(pixel[3]);
        for channel in &mut pixel[..3] {
            *channel = ((u16::from(*channel) * alpha + 127) / 255) as u8;
        }
    }
}

/// Straight (non-premultiplied) RGBA over [`BACKDROP`].
fn flatten_alpha(buffer: &[u8], width: usize, stride: usize, height: u32) -> Vec<u8> {
    let mut rgb = Vec::with_capacity(width * height as usize * 3);
    for row in buffer.chunks(stride).take(height as usize) {
        for pixel in row[..width * 4].chunks_exact(4) {
            let alpha = u16::from(pixel[3]);
            for &channel in &pixel[..3] {
                let blended =
                    (u16::from(channel) * alpha + u16::from(BACKDROP) * (255 - alpha)) / 255;
                rgb.push(blended as u8);
            }
        }
    }
    rgb
}

/// Resamples to `width × height`; a copy when the size is unchanged.
pub(crate) fn downscale(image: &Thumbnail, width: u32, height: u32) -> Thumbnail {
    resample(&image.pixels, image.width, image.height, width, height)
}

/// Lanczos 3 resampling of packed RGB8 rows.
pub(crate) fn resample(
    pixels: &[u8],
    width: u32,
    height: u32,
    target_width: u32,
    target_height: u32,
) -> Thumbnail {
    if (target_width, target_height) == (width, height) {
        return Thumbnail {
            width,
            height,
            pixels: pixels.to_vec(),
        };
    }
    let source = resize::images::ImageRef::new(width, height, pixels, resize::PixelType::U8x3)
        .expect("pixel buffer matches its dimensions");
    let mut target =
        resize::images::Image::new(target_width, target_height, resize::PixelType::U8x3);
    resize::Resizer::new()
        .resize(
            &source,
            &mut target,
            &resize::ResizeOptions::new()
                .resize_alg(resize::ResizeAlg::Convolution(resize::FilterType::Lanczos3)),
        )
        .expect("same pixel type on both sides");
    Thumbnail {
        width: target_width,
        height: target_height,
        pixels: target.into_vec(),
    }
}

/// Encodes a cached thumbnail; `header` goes in an `APP15` segment.
pub(crate) fn encode(image: &Thumbnail, header: Vec<u8>) -> Result<Vec<u8>, ThumbnailError> {
    let mut out = Vec::with_capacity(64 * 1024);
    let mut encoder = Encoder::new(&mut out, JPEG_QUALITY);
    let encode_error =
        |error: jpeg_encoder::EncodingError| ThumbnailError::Decode(error.to_string());
    encoder.add_app_segment(15, header).map_err(encode_error)?;
    let side =
        |value: u32| u16::try_from(value).map_err(|_| ThumbnailError::Decode("too large".into()));
    encoder
        .encode(
            &image.pixels,
            side(image.width)?,
            side(image.height)?,
            ColorType::Rgb,
        )
        .map_err(encode_error)?;
    Ok(out)
}

/// Decodes one of our own cached thumbnails: trusted, so in process.
pub(crate) fn decode(jpeg: &[u8]) -> Option<Thumbnail> {
    let options = DecoderOptions::default()
        .jpeg_set_out_colorspace(ColorSpace::RGB)
        .set_max_width(usize::from(u16::MAX))
        .set_max_height(usize::from(u16::MAX));
    let mut decoder = zune_jpeg::JpegDecoder::new_with_options(std::io::Cursor::new(jpeg), options);
    let pixels = decoder.decode().ok()?;
    let info = decoder.info()?;
    let (width, height) = (u32::from(info.width), u32::from(info.height));
    (pixels.len() == width as usize * height as usize * 3).then_some(Thumbnail {
        width,
        height,
        pixels,
    })
}

#[cfg(test)]
mod tests;
