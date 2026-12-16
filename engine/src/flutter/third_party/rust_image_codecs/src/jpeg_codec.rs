// Copyright 2013 The Flutter Authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! JPEG decoding on top of `libjpeg-turbo-rs`, a pure Rust reimplementation of
//! libjpeg-turbo, which takes the place of the bundled C library.

use libjpeg_turbo_rs::{decompress_to, PixelFormat};

use crate::OpenError;

/// A fully decoded baseline/progressive JPEG, 8-bit RGBA.
pub struct JpegImage {
  pub width: u32,
  pub height: u32,
  pub rgba: Vec<u8>,
  /// The embedded ICC profile, if any, so the engine can tag wide gamut
  /// content instead of assuming sRGB.
  pub icc: Vec<u8>,
}

pub fn open(data: &[u8]) -> Result<JpegImage, OpenError> {
  // Asking for RGBA directly keeps the colour conversion (grayscale, CMYK,
  // YCCK, Adobe inverted CMYK, ...) inside the decoder.
  let image = decompress_to(data, PixelFormat::Rgba)
    .map_err(|error| OpenError::Invalid(format!("jpeg: {error}")))?;

  let width = image.width;
  let height = image.height;
  if width == 0 || height == 0 {
    return Err(OpenError::Invalid("jpeg: zero sized image".to_string()));
  }
  if image.data.len() != width * height * 4 {
    return Err(OpenError::Invalid(format!(
      "jpeg: unexpected buffer size {} for {width}x{height} RGBA",
      image.data.len()
    )));
  }

  Ok(JpegImage {
    width: width as u32,
    height: height as u32,
    rgba: image.data,
    icc: image.icc_profile.unwrap_or_default(),
  })
}
