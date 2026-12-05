// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Themes: a whole photo described by DINOv2 ViT-S/14 (Meta, Apache-2.0),
//! so that photos alike, a car, a meal, a speaker, have close vectors.
//! Tag suggestions compare a photo with the photos already carrying a tag.
//!
//! Preprocessing as the model's `preprocessor_config.json`: the short side
//! resized to 256 pixels (bicubic), the centre 224 × 224 cropped, each
//! channel scaled to 0..1 then normalised with ImageNet's mean and
//! deviation. The vector is the class token of the model's normalised
//! last hidden state (what Transformers calls its pooled output), 384
//! values, scaled to unit length.

use std::path::Path;

use fast_image_resize as resize;
use glister_media::Thumbnail;
use ort::{session::Session, value::TensorRef};

use crate::{Embedding, FaceError};

/// Identifies the model and its preprocessing: vectors of different
/// identifiers are not comparable.
pub const THEME_EMBEDDER_ID: &str = "dinov2-small";
/// The file of the model in the models directory.
pub const THEME_MODEL_FILE: &str = "dinov2_small.onnx";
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

    /// Decodes the photo at `path` (sandboxed, oriented, reduced) and
    /// describes it.
    pub fn embed_file(&mut self, path: &Path) -> Result<Embedding, FaceError> {
        let image =
            glister_media::decode_photo_reduced(path, &gio::Cancellable::new(), RESIZE_SHORT_EDGE)?;
        self.embed(&image)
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
