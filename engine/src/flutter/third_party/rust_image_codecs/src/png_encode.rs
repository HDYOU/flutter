// Copyright 2013 The Flutter Authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! PNG encoding.
//!
//! The engine used to encode with `SkPngEncoder`, which is built on libpng.
//! `Image.toByteData(format: png)` and the rasterizer's picture serialisation
//! both need an encoder, so this module provides one with the same crate that
//! backs PNG decoding.
//!
//! Input is 8-bit, unpremultiplied RGBA with a caller chosen row stride;
//! output is a PNG with an RGBA colour type, which is what Skia produced.

use std::io::Cursor;

/// Encode `width` x `height` RGBA pixels as a PNG.
///
/// `row_bytes` must be at least `width * 4`; anything beyond that per row is
/// padding and is dropped.
pub fn encode(
  width: u32,
  height: u32,
  rgba: &[u8],
  row_bytes: usize,
) -> Result<Vec<u8>, String> {
  if width == 0 || height == 0 {
    return Err("cannot encode an empty image".to_string());
  }
  let src_stride = width as usize * 4;
  if row_bytes < src_stride {
    return Err(format!("row stride {row_bytes} < {src_stride}"));
  }
  let required = (height as usize - 1) * row_bytes + src_stride;
  if rgba.len() < required {
    return Err(format!(
      "buffer holds {} bytes, needed {required}",
      rgba.len()
    ));
  }

  // The encoder wants tightly packed rows, so copy when the caller's stride has
  // padding.
  let compact;
  let pixels: &[u8] = if row_bytes == src_stride {
    &rgba[..src_stride * height as usize]
  } else {
    let mut buffer = Vec::with_capacity(src_stride * height as usize);
    for y in 0..height as usize {
      buffer.extend_from_slice(&rgba[y * row_bytes..y * row_bytes + src_stride]);
    }
    compact = buffer;
    &compact
  };

  let mut out = Cursor::new(Vec::new());
  {
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder
      .write_header()
      .map_err(|error| format!("could not write PNG header: {error}"))?;
    writer
      .write_image_data(pixels)
      .map_err(|error| format!("could not write PNG pixels: {error}"))?;
    writer
      .finish()
      .map_err(|error| format!("could not finish PNG: {error}"))?;
  }
  Ok(out.into_inner())
}
