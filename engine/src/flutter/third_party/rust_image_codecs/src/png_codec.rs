// Copyright 2013 The Flutter Authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! PNG decoding on top of the `image-png` crate (`png` on crates.io), which
//! takes the place of the bundled libpng.
//!
//! Animated PNGs are declined here on purpose: `flutter::APNGImageGenerator`
//! already demuxes APNG itself and owns the frame disposal/blending logic, so
//! this module only handles single frame PNGs.

use png::{BitDepth, ColorType, Decoder, OutputInfo};

use crate::OpenError;

/// A fully decoded PNG, 8-bit RGBA, unpremultiplied.
pub struct PngImage {
  pub width: u32,
  pub height: u32,
  pub rgba: Vec<u8>,
  pub has_alpha: bool,
  /// The embedded ICC profile, if any. Handed to Skia so that wide gamut
  /// content keeps its colour space instead of being flattened to sRGB.
  pub icc: Vec<u8>,
}

pub fn open(data: &[u8]) -> Result<PngImage, OpenError> {
  // `png` needs a `BufRead + Seek`; the bytes are already in memory.
  let mut decoder = Decoder::new(std::io::Cursor::new(data));
  decoder.set_transformations(png::Transformations::normalize_to_color8());

  let mut reader = decoder.read_info().map_err(invalid)?;

  let (width, height, has_alpha, icc) = {
    let info = reader.info();
    if info.animation_control.is_some() || info.frame_control.is_some() {
      return Err(OpenError::Unsupported);
    }
    if info.bit_depth == BitDepth::Sixteen {
      // 16-bit PNGs are the usual carrier of extended range content; Skia
      // hands them to the engine as F16 so Impeller can render them without
      // clipping. Downgrading them to 8 bits here would silently lose that, so
      // decline and let the caller fall back.
      return Err(OpenError::Unsupported);
    }
    let has_alpha = match info.color_type {
      ColorType::GrayscaleAlpha | ColorType::Rgba => true,
      _ => info.trns.is_some(),
    };
    let icc = info.icc_profile.as_ref().map(|data| data.to_vec()).unwrap_or_default();
    (info.width, info.height, has_alpha, icc)
  };

  if width == 0 || height == 0 {
    return Err(OpenError::Invalid("png: zero sized image".to_string()));
  }

  let buffer_size = reader
    .output_buffer_size()
    .ok_or_else(|| OpenError::Invalid("png: image too large".to_string()))?;

  let mut buffer = vec![0u8; buffer_size];
  let output = reader.next_frame(&mut buffer).map_err(invalid)?;
  let rgba = to_rgba(&output, &buffer[..output.buffer_size()])?;

  Ok(PngImage { width, height, rgba, has_alpha, icc })
}

fn invalid(error: png::DecodingError) -> OpenError {
  OpenError::Invalid(format!("png: {error}"))
}

fn sample_bytes(bit_depth: BitDepth) -> Result<usize, OpenError> {
  match bit_depth {
    BitDepth::Eight => Ok(1),
    BitDepth::Sixteen => Ok(2),
    other => Err(OpenError::Invalid(format!("png: unsupported bit depth {other:?}"))),
  }
}

fn channels(color_type: ColorType) -> Result<usize, OpenError> {
  match color_type {
    ColorType::Grayscale => Ok(1),
    ColorType::GrayscaleAlpha => Ok(2),
    ColorType::Rgb => Ok(3),
    ColorType::Rgba => Ok(4),
    other => Err(OpenError::Invalid(format!("png: unsupported color type {other:?}"))),
  }
}

/// Expand the decoder's output into tightly packed, unpremultiplied RGBA.
fn to_rgba(info: &OutputInfo, buffer: &[u8]) -> Result<Vec<u8>, OpenError> {
  let width = info.width as usize;
  let height = info.height as usize;
  let sample_bytes = sample_bytes(info.bit_depth)?;
  let channels = channels(info.color_type)?;
  let stride = info.line_size;

  if stride < width * channels * sample_bytes {
    return Err(OpenError::Invalid("png: truncated scanline".to_string()));
  }
  if buffer.len() < stride * height {
    return Err(OpenError::Invalid("png: truncated image".to_string()));
  }

  let mut rgba = vec![0u8; width * height * 4];
  for y in 0..height {
    let row = &buffer[y * stride..(y + 1) * stride];
    let out = &mut rgba[y * width * 4..(y + 1) * width * 4];
    for x in 0..width {
      let pixel = x * channels * sample_bytes;
      // 16-bit samples are big endian; the high byte is the 8-bit result.
      let sample = |index: usize| row[pixel + index * sample_bytes];
      let (r, g, b, a) = match channels {
        1 => {
          let l = sample(0);
          (l, l, l, 255)
        }
        2 => {
          let l = sample(0);
          (l, l, l, sample(1))
        }
        3 => (sample(0), sample(1), sample(2), 255),
        _ => (sample(0), sample(1), sample(2), sample(3)),
      };
      out[x * 4] = r;
      out[x * 4 + 1] = g;
      out[x * 4 + 2] = b;
      out[x * 4 + 3] = a;
    }
  }
  Ok(rgba)
}
