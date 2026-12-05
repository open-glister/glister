// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Screen-sized copies of the viewer's pictures.
//!
//! The paint that first draws a texture uploads it to the GPU: about 3 ms
//! per megapixel, so 35 to 40 ms for a 12 MP photo and up to 160 ms for a
//! 48 MP one in power-saver mode. The viewer draws a copy no larger than
//! the screen instead, made off the GTK thread, while the picture shows no
//! larger than the copy; zoomed past it, it draws the full picture.

use fast_image_resize as resize;
use gtk::{gdk, glib, prelude::*};

/// The size of a `width` by `height` picture shrunk, keeping its shape, to
/// fit within `bounds`, rounded up: never smaller than the picture shows
/// at that size. `None` when it fits already.
pub fn shrunk_size(
    width: u32,
    height: u32,
    (max_width, max_height): (u32, u32),
) -> Option<(u32, u32)> {
    if width <= max_width && height <= max_height {
        return None;
    }
    let scale =
        (f64::from(max_width) / f64::from(width)).min(f64::from(max_height) / f64::from(height));
    let shrink = |size: u32| ((f64::from(size) * scale).ceil() as u32).clamp(1, size);
    Some((shrink(width), shrink(height)))
}

/// `texture` shrunk to fit within `bounds` device pixels, with the same
/// colours, or `None` when it fits already or its memory format is not
/// one decoders give (8-bit RGB, premultiplied RGBA).
pub fn screen_copy(texture: &gdk::Texture, bounds: (u32, u32)) -> Option<gdk::Texture> {
    let (width, height) = (texture.width() as u32, texture.height() as u32);
    let (target_width, target_height) = shrunk_size(width, height, bounds)?;
    let format = texture.format();
    let (pixel_type, bytes_per_pixel) = match format {
        gdk::MemoryFormat::R8g8b8 | gdk::MemoryFormat::B8g8r8 => (resize::PixelType::U8x3, 3),
        gdk::MemoryFormat::R8g8b8a8Premultiplied
        | gdk::MemoryFormat::B8g8r8a8Premultiplied
        | gdk::MemoryFormat::A8r8g8b8Premultiplied => (resize::PixelType::U8x4, 4),
        _ => return None,
    };
    let mut downloader = gdk::TextureDownloader::new(texture);
    downloader.set_format(format);
    downloader.set_color_state(&texture.color_state());
    let (bytes, stride) = downloader.download_bytes();
    let row = width as usize * bytes_per_pixel;
    let packed: std::borrow::Cow<[u8]> = if stride == row {
        std::borrow::Cow::Borrowed(&bytes[..row * height as usize])
    } else {
        bytes
            .chunks(stride)
            .take(height as usize)
            .flat_map(|line| &line[..row])
            .copied()
            .collect()
    };
    let source = resize::images::ImageRef::new(width, height, &packed, pixel_type).ok()?;
    let mut target = resize::images::Image::new(target_width, target_height, pixel_type);
    resize::Resizer::new()
        .resize(
            &source,
            &mut target,
            // Premultiplied already: the alpha needs no multiplying.
            &resize::ResizeOptions::new()
                .resize_alg(resize::ResizeAlg::Convolution(resize::FilterType::Lanczos3))
                .use_alpha(false),
        )
        .ok()?;
    let copy = gdk::MemoryTextureBuilder::new()
        .set_width(target_width as i32)
        .set_height(target_height as i32)
        .set_format(format)
        .set_color_state(&texture.color_state())
        .set_bytes(Some(&glib::Bytes::from_owned(target.into_vec())))
        .set_stride(target_width as usize * bytes_per_pixel)
        .build();
    Some(copy)
}

/// A job making [`screen_copy`] of `texture` later, on another thread,
/// that holds it weakly: while queued it keeps no pixels alive, and once
/// nobody else holds the texture it skips.
pub fn screen_copy_job(
    texture: &gdk::Texture,
    bounds: (u32, u32),
) -> impl FnOnce() -> Option<gdk::Texture> + Send + 'static {
    let texture = texture.downgrade();
    move || screen_copy(&texture.upgrade()?, bounds)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `width` by `height` picture in `format`, its top half red and
    /// its bottom half blue, opaque.
    fn halves(width: u32, height: u32, format: gdk::MemoryFormat) -> gdk::Texture {
        let (red, blue): (&[u8], &[u8]) = match format {
            gdk::MemoryFormat::R8g8b8 => (&[255, 0, 0], &[0, 0, 255]),
            _ => (&[255, 0, 0, 255], &[0, 0, 255, 255]),
        };
        let pixels: Vec<u8> = (0..height)
            .flat_map(|y| (0..width).map(move |_| if y < height / 2 { red } else { blue }))
            .flatten()
            .copied()
            .collect();
        gdk::MemoryTexture::new(
            width as i32,
            height as i32,
            format,
            &glib::Bytes::from_owned(pixels),
            width as usize * red.len(),
        )
        .upcast()
    }

    fn pixel(texture: &gdk::Texture, x: usize, y: usize) -> Vec<u8> {
        let mut downloader = gdk::TextureDownloader::new(texture);
        downloader.set_format(texture.format());
        let (bytes, stride) = downloader.download_bytes();
        let size = match texture.format() {
            gdk::MemoryFormat::R8g8b8 => 3,
            _ => 4,
        };
        bytes[y * stride + x * size..][..size].to_vec()
    }

    #[test]
    fn a_picture_shrinks_to_the_screen_at_each_scale() {
        // A 1920x1200 screen at 100 %, 150 % and 200 %, in device pixels.
        let screens = [(1920, 1200), (2880, 1800), (3840, 2400)];
        let copies = [(1600, 1200), (2400, 1800), (3200, 2400)];
        // 12 MP and 48 MP, 4:3: as large as the screen allows.
        for picture in [(4000, 3000), (8000, 6000)] {
            for (screen, copy) in screens.iter().zip(copies) {
                assert_eq!(shrunk_size(picture.0, picture.1, *screen), Some(copy));
            }
        }
        // Upright: as high as the screen.
        assert_eq!(shrunk_size(3000, 4000, (1920, 1200)), Some((900, 1200)));
        // Rounded up, never smaller than shown.
        assert_eq!(shrunk_size(4001, 3000, (1920, 1200)), Some((1601, 1200)));
        // Already no larger: none.
        assert_eq!(shrunk_size(1600, 1200, (1920, 1200)), None);
        assert_eq!(shrunk_size(4000, 3000, (4000, 3000)), None);
    }

    #[test]
    fn an_abandoned_job_keeps_no_pixels_and_skips() {
        let picture = halves(300, 400, gdk::MemoryFormat::R8g8b8);
        let wanted = screen_copy_job(&picture, (150, 150));
        assert!(wanted().is_some());

        let job = screen_copy_job(&picture, (150, 150));
        let weak = picture.downgrade();
        drop(picture);
        // Queued, the job does not keep the picture alive.
        assert!(weak.upgrade().is_none());
        assert!(job().is_none());
    }

    #[test]
    fn a_copy_keeps_the_pictures_orientation_and_colours() {
        for format in [
            gdk::MemoryFormat::R8g8b8,
            gdk::MemoryFormat::R8g8b8a8Premultiplied,
        ] {
            // An upright picture, as decoders hand them over.
            let picture = halves(300, 400, format);
            let copy = screen_copy(&picture, (150, 150)).expect("a smaller copy");
            assert_eq!((copy.width(), copy.height()), (113, 150));
            assert_eq!(copy.format(), format);
            // Red on top, blue below, to a rounding.
            let near = |found: Vec<u8>, wanted: [u8; 3]| {
                found[..3]
                    .iter()
                    .zip(wanted)
                    .all(|(found, wanted)| found.abs_diff(wanted) <= 1)
            };
            assert!(near(pixel(&copy, 0, 0), [255, 0, 0]));
            assert!(near(pixel(&copy, 112, 149), [0, 0, 255]));
            // Still opaque: premultiplied alpha is not multiplied again.
            if format != gdk::MemoryFormat::R8g8b8 {
                assert!(pixel(&copy, 56, 10)[3] >= 254);
            }
        }
        // No larger than the screen already: no copy.
        assert!(screen_copy(&halves(300, 400, gdk::MemoryFormat::R8g8b8), (400, 400)).is_none());
    }
}
