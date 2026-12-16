// Copyright 2013 The Flutter Authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! WebP decoding on top of `wpd`, which takes the place of the bundled libwebp.
//!
//! Frames are handed out composited: every picture is the full canvas with the
//! frame already blended in. `flutter::MultiFrameCodec` then only has to copy
//! the pixels it gets, which is why the frame info reported to the C++ side
//! always describes a full-canvas frame that replaces its predecessor.

use wpd::api::{Decoder, Format, Metadata};

use crate::OpenError;

pub struct WebpImage {
  decoder: Box<Decoder<'static>>,
  pub width: u32,
  pub height: u32,
  pub frame_count: u32,
  pub loop_count: u32,
  pub has_alpha: bool,
  /// The embedded ICC profile, if any.
  pub icc: Vec<u8>,
  /// The index of the frame `decoder` will hand out next.
  next_index: u32,
  scratch: Vec<u8>,
}

/// A frame's display metadata, in the shape Flutter's `ImageGenerator` wants.
pub struct WebpFrameInfo {
  pub duration_ms: u32,
  pub width: u32,
  pub height: u32,
  pub has_alpha: bool,
}

impl WebpImage {
  pub fn open(data: &[u8]) -> Result<WebpImage, OpenError> {
    let mut decoder = Box::new(Decoder::new());
    decoder
      .set_format(Format::Rgba)
      .map_err(|error| OpenError::Invalid(format!("webp: {error}")))?;
    // Copies the payload; the caller's buffer may go away after this returns.
    decoder
      .open(data)
      .map_err(|error| OpenError::Invalid(format!("webp: {error}")))?;

    let info = decoder.info().map_err(|error| OpenError::Invalid(format!("webp: {error}")))?;
    if info.width <= 0 || info.height <= 0 {
      return Err(OpenError::Invalid("webp: zero sized image".to_string()));
    }

    let width = info.width as u32;
    let height = info.height as u32;
    let icc = decoder
      .metadata(Metadata::Iccp)
      .map(|profile| profile.to_vec())
      .unwrap_or_default();
    Ok(WebpImage {
      decoder,
      width,
      height,
      frame_count: info.frame_count.max(1) as u32,
      loop_count: info.loop_count.max(0) as u32,
      has_alpha: info.has_alpha,
      icc,
      next_index: 0,
      scratch: vec![0u8; width as usize * height as usize * 4],
    })
  }

  pub fn frame_info(&mut self, frame: u32) -> Result<WebpFrameInfo, String> {
    let info = self
      .decoder
      .frame_info(frame as i32)
      .map_err(|error| format!("webp: frame {frame}: {error}"))?;
    Ok(WebpFrameInfo {
      duration_ms: info.duration.max(0) as u32,
      // Composited frames always cover the whole canvas.
      width: self.width,
      height: self.height,
      has_alpha: info.has_alpha || self.has_alpha,
    })
  }

  /// Decode `frame` into `dst`, which is `row_bytes` wide and at least
  /// `height` rows tall. Frames must be requested in increasing order unless
  /// the stream is rewound, which this handles on the caller's behalf.
  pub fn decode_frame(
    &mut self,
    frame: u32,
    dst: &mut [u8],
    row_bytes: usize,
  ) -> Result<(), String> {
    let canvas_stride = self.width as usize * 4;
    if row_bytes < canvas_stride {
      return Err(format!("webp: row stride {row_bytes} < {canvas_stride}"));
    }
    let required = (self.height as usize).saturating_sub(1) * row_bytes + canvas_stride;
    if dst.len() < required {
      return Err(format!("webp: destination {}/{} bytes, needed {required}", dst.len(), dst.len()));
    }
    if frame >= self.frame_count && self.frame_count != 0 {
      return Err(format!("webp: frame {frame} out of range"));
    }

    if frame < self.next_index {
      self.decoder.rewind().map_err(|error| format!("webp: rewind: {error}"))?;
      self.next_index = 0;
    }

    while self.next_index <= frame {
      let index = self.next_index;
      let picture = self
        .decoder
        .next_frame_into(&mut self.scratch, canvas_stride)
        .map_err(|error| format!("webp: frame {index}: {error}"))?
        .ok_or_else(|| format!("webp: frame {index} missing"))?;

      if index == frame {
        let height = (picture.height() as usize).min(self.height as usize);
        for (y, row) in picture.rows_of(0).take(height).enumerate() {
          let start = y * row_bytes;
          let row = &row[..row.len().min(canvas_stride)];
          dst[start..start + row.len()].copy_from_slice(row);
        }
        self.next_index = index + 1;
        return Ok(());
      }
      self.next_index = index + 1;
    }

    Err(format!("webp: frame {frame} out of range"))
  }
}
