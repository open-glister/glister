// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Themes: a whole picture described by DINOv2 ViT-S/14 (Meta, Apache-2.0),
//! so that pictures alike, a car, a meal, a speaker, have close vectors.
//! Tag suggestions compare an item with the items already carrying a tag.
//!
//! A photo is described from its cached thumbnail, unedited
//! (`glister_media::ThumbnailCache::unedited_picture`): the reduced copy
//! the grid shows, made once for both, and all the model looks at. A
//! video is described by the frames along it
//! (`glister_media::video_frames`), one vector each: a clip moves on from
//! what it opened on, and its poster alone misses what comes next. The
//! frames are not kept, only their vectors.
//! Preprocessing as the model's `preprocessor_config.json`: the short side
//! resized to 256 pixels (bicubic), the centre 224 × 224 cropped, each
//! channel scaled to 0..1 then normalised with ImageNet's mean and
//! deviation. The vector is the class token of the model's normalised
//! last hidden state (what Transformers calls its pooled output), 384
//! values, scaled to unit length.
//!
//! The application never loads the model: it starts
//! `glister-themes-worker` for a pass and sends it one [`Describe`] per
//! line, a JSON object; the worker answers each with one [`Described`]
//! line carrying the same `id`, in completion order, and exits once its
//! input closes. What the pass held goes back to the system with it.

use std::path::{Path, PathBuf};

use fast_image_resize as resize;
use glister_media::Thumbnail;
use ort::{session::Session, value::TensorRef};
use serde::{Deserialize, Serialize};

use crate::{Embedding, FaceError};

/// A photo or a video for `glister-themes-worker` to describe.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Describe {
    pub id: u64,
    /// As bytes: Linux file names need not be UTF-8.
    #[serde(with = "crate::protocol::path_bytes")]
    pub path: PathBuf,
    /// The item's key in the thumbnail cache: a photo is described from
    /// its thumbnail.
    pub key: String,
    /// A video: described by the frames along it.
    pub video: bool,
}

/// The worker's answer to a [`Describe`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Described {
    pub id: u64,
    pub theme: Theme,
}

/// What the worker found of a photo or a video.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    /// One vector for a photo; one for each frame looked at in a video,
    /// in the video's order.
    Vectors(Vec<Vec<f32>>),
    /// The file cannot be decoded: not to be tried again.
    Undecodable,
    /// The file could not be read now: to be tried again.
    Unread,
}

/// A message as its line.
pub fn line(message: &impl Serialize) -> Vec<u8> {
    let mut line = serde_json::to_vec(message).expect("messages serialise");
    line.push(b'\n');
    line
}

/// The message `line` holds, if it is one.
pub fn message<T: for<'de> Deserialize<'de>>(line: &str) -> Option<T> {
    serde_json::from_str(line).ok()
}

/// Identifies the model and its preprocessing: vectors of different
/// identifiers are not comparable.
pub const THEME_EMBEDDER_ID: &str = "dinov2-small-f16";
/// The file of the model in the models directory.
pub const THEME_MODEL_FILE: &str = "dinov2_small_f16.onnx";
/// Values in a theme vector.
pub const THEME_DIMENSIONS: usize = 384;
/// Side of the square the model sees.
pub const INPUT_SIZE: u32 = 224;
/// Short side the photo is resized to before the centre is cropped.
pub const RESIZE_SHORT_EDGE: u32 = 256;
const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
const DEVIATION: [f32; 3] = [0.229, 0.224, 0.225];

pub struct ThemeEmbedder {
    session: Session,
    /// Reused planar input buffer.
    input: Vec<f32>,
}

impl ThemeEmbedder {
    pub fn new(model: &Path, threads: usize) -> Result<Self, FaceError> {
        Ok(Self {
            session: crate::runtime::session(model, threads)?,
            input: Vec::new(),
        })
    }

    /// Describes a decoded, oriented image.
    pub fn embed(&mut self, image: &Thumbnail) -> Result<Embedding, FaceError> {
        let square = model_input(image);
        let side = INPUT_SIZE as usize;
        let plane = side * side;
        self.input.clear();
        self.input.resize(3 * plane, 0.0);
        for (at, rgb) in square.chunks_exact(3).enumerate() {
            for (channel, &value) in rgb.iter().enumerate() {
                self.input[channel * plane + at] =
                    (f32::from(value) / 255.0 - MEAN[channel]) / DEVIATION[channel];
            }
        }
        let input = TensorRef::from_array_view(([1, 3, side, side], &self.input[..]))?;
        let outputs = self.session.run(ort::inputs![input])?;
        // `last_hidden_state`, 1 × tokens × 384, normalised: the class
        // token comes first.
        let (shape, tokens) = outputs[0].try_extract_tensor::<f32>()?;
        let width = usize::try_from(shape[shape.len() - 1]).unwrap_or(0);
        if shape.len() != 3 || width != THEME_DIMENSIONS || tokens.len() < width {
            return Err(FaceError::Model(format!("DINOv2 returned shape {shape:?}")));
        }
        Embedding::normalized(tokens[..width].to_vec())
            .ok_or_else(|| FaceError::Model("DINOv2 returned a zero or invalid vector".into()))
    }
}

/// `image` resized so its short side is [`RESIZE_SHORT_EDGE`] (bicubic),
/// then its centre [`INPUT_SIZE`] square, packed RGB.
fn model_input(image: &Thumbnail) -> Vec<u8> {
    let (width, height) = (image.width.max(1), image.height.max(1));
    let scale = f64::from(RESIZE_SHORT_EDGE) / f64::from(width.min(height));
    let side = |value: u32| ((f64::from(value) * scale).round() as u32).max(INPUT_SIZE);
    let (resized_width, resized_height) = (side(width), side(height));
    let source =
        resize::images::ImageRef::new(width, height, &image.pixels, resize::PixelType::U8x3)
            .expect("pixel buffer matches its dimensions");
    let mut resized =
        resize::images::Image::new(resized_width, resized_height, resize::PixelType::U8x3);
    resize::Resizer::new()
        .resize(
            &source,
            &mut resized,
            &resize::ResizeOptions::new().resize_alg(resize::ResizeAlg::Convolution(
                resize::FilterType::CatmullRom,
            )),
        )
        .expect("same pixel type on both sides");
    let pixels = resized.into_vec();
    let left = ((resized_width - INPUT_SIZE) / 2) as usize;
    let top = ((resized_height - INPUT_SIZE) / 2) as usize;
    let side = INPUT_SIZE as usize;
    let mut square = Vec::with_capacity(side * side * 3);
    for row in top..top + side {
        let start = (row * resized_width as usize + left) * 3;
        square.extend_from_slice(&pixels[start..start + side * 3]);
    }
    square
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_round_trip_as_lines() {
        use std::os::unix::ffi::OsStrExt;
        let request = Describe {
            id: 7,
            // Not UTF-8: Latin-1 "café".
            path: PathBuf::from(std::ffi::OsStr::from_bytes(b"/photos/caf\xe9.jpg")),
            key: "item-7".into(),
            video: true,
        };
        let sent = String::from_utf8(line(&request)).expect("JSON is UTF-8");
        assert!(sent.ends_with('\n') && !sent.trim_end().contains('\n'));
        assert_eq!(message::<Describe>(&sent), Some(request));
        for theme in [
            Theme::Vectors(vec![vec![0.25, -1.0e-7, 0.123_456_79], vec![1.0]]),
            Theme::Undecodable,
            Theme::Unread,
        ] {
            let answer = Described { id: 7, theme };
            let sent = String::from_utf8(line(&answer)).expect("JSON is UTF-8");
            assert_eq!(message::<Described>(&sent), Some(answer));
        }
        assert_eq!(message::<Described>("not an answer\n"), None);
    }

    #[test]
    fn the_model_sees_the_centre_square() {
        // 600 × 300: resized to 512 × 256, centre 224 cropped from x = 144.
        let mut pixels = Vec::new();
        for _ in 0..300 {
            for x in 0..600_u32 {
                let value = if x < 300 { 0 } else { 255 };
                pixels.extend_from_slice(&[value, value, value]);
            }
        }
        let image = Thumbnail {
            width: 600,
            height: 300,
            pixels,
        };
        let square = model_input(&image);
        assert_eq!(square.len(), 224 * 224 * 3);
        // Left edge dark, right edge light, as the picture's centre.
        assert!(square[0] < 10);
        assert!(square[223 * 3] > 245);
    }
}
