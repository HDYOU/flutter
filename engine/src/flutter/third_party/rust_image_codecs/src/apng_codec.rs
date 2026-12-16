// Copyright 2013 The Flutter Authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Animated PNG decoding.
//!
//! Skia decodes APNG frames with `SkPngCodec`, i.e. with libpng. The engine's
//! `flutter::APNGImageGenerator` drives that codec directly, so with libpng
//! gone the frames have to come from here instead.
//!
//! Each frame of an APNG is a sub-image: `fcTL` gives its rectangle, blending
//! and disposal, and `fdAT` carries the same zlib compressed scanlines an
//! `IDAT` chunk would. To decode a frame this module rebuilds a minimal PNG
//! around that payload (the trick Skia's APNG support uses too) and runs it
//! through [`crate::png_codec`], then composites the result onto the canvas.
//!
//! Frames are handed out composited, so the engine only has to copy pixels:
//! see `flutter::MultiFrameCodec`.

use crate::png_codec;
use crate::OpenError;

const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

struct Frame {
  x: u32,
  y: u32,
  width: u32,
  height: u32,
  duration_ms: u32,
  dispose: u8,
  blend: u8,
  /// The zlib compressed scanlines of this frame.
  data: Vec<u8>,
}

pub struct ApngImage {
  width: u32,
  height: u32,
  bit_depth: u8,
  color_type: u8,
  palette: Option<Vec<u8>>,
  trns: Option<Vec<u8>>,
  frames: Vec<Frame>,
  next_index: usize,
  /// The canvas frames are composited onto, 8-bit RGBA.
  canvas: Vec<u8>,
  /// The canvas as it was before the previous frame was drawn, for the
  /// `dispose_op` of `previous`.
  saved: Vec<u8>,
  pub loop_count: u32,
  pub has_alpha: bool,
}

/// Whether `data` is an animated PNG, i.e. a PNG with an `acTL` chunk.
pub fn is_animated(data: &[u8]) -> bool {
  if data.len() < 8 || data[..8] != SIGNATURE {
    return false;
  }
  let mut offset = 8;
  while offset + 8 <= data.len() {
    let length = u32::from_be_bytes([data[offset], data[offset + 1], data[offset + 2], data[offset + 3]]) as usize;
    let kind = &data[offset + 4..offset + 8];
    if kind == b"acTL" {
      return true;
    }
    // Stop at the first pixel data: `acTL` has to come before it.
    if kind == b"IDAT" {
      return false;
    }
    offset = match offset.checked_add(12).and_then(|next| next.checked_add(length)) {
      Some(next) => next,
      None => return false,
    };
  }
  false
}

pub fn open(data: &[u8]) -> Result<ApngImage, OpenError> {
  let invalid = |message: &str| OpenError::Invalid(format!("apng: {message}"));

  if data.len() < 8 || data[..8] != SIGNATURE {
    return Err(invalid("missing signature"));
  }

  let mut width = 0u32;
  let mut height = 0u32;
  let mut bit_depth = 0u8;
  let mut color_type = 0u8;
  let mut palette = None;
  let mut trns = None;
  let mut frames: Vec<Frame> = Vec::new();
  let mut idat: Vec<u8> = Vec::new();
  let mut saw_fctl = false;
  // Set when the `IDAT` image is a separate default frame rather than the
  // first animation frame.
  let mut default_image_first = false;
  let mut loop_count = 0u32;

  let mut offset = 8;
  while offset + 8 <= data.len() {
    let length = u32::from_be_bytes([
      data[offset],
      data[offset + 1],
      data[offset + 2],
      data[offset + 3],
    ]) as usize;
    let kind = &data[offset + 4..offset + 8];
    let body_start = offset + 8;
    let body_end = match body_start.checked_add(length) {
      Some(end) if end <= data.len() => end,
      _ => return Err(invalid("truncated chunk")),
    };
    let body = &data[body_start..body_end];

    match kind {
      b"IHDR" => {
        if body.len() < 13 {
          return Err(invalid("truncated header"));
        }
        width = u32::from_be_bytes([body[0], body[1], body[2], body[3]]);
        height = u32::from_be_bytes([body[4], body[5], body[6], body[7]]);
        bit_depth = body[8];
        color_type = body[9];
        if width == 0 || height == 0 {
          return Err(invalid("zero sized image"));
        }
      },
      b"acTL" => {
        if body.len() < 8 {
          return Err(invalid("truncated animation control"));
        }
        loop_count = u32::from_be_bytes([body[4], body[5], body[6], body[7]]);
      },
      b"fcTL" => {
        if body.len() < 26 {
          return Err(invalid("truncated frame control"));
        }
        let frame_width = u32::from_be_bytes([body[4], body[5], body[6], body[7]]);
        let frame_height = u32::from_be_bytes([body[8], body[9], body[10], body[11]]);
        let x = u32::from_be_bytes([body[12], body[13], body[14], body[15]]);
        let y = u32::from_be_bytes([body[16], body[17], body[18], body[19]]);
        let delay_num = u16::from_be_bytes([body[20], body[21]]);
        let delay_den = u16::from_be_bytes([body[22], body[23]]);
        if frame_width == 0 || frame_height == 0 {
          return Err(invalid("zero sized frame"));
        }
        if x + frame_width > width || y + frame_height > height {
          return Err(invalid("frame outside the canvas"));
        }
        // A zero denominator means hundredths of a second, per the spec.
        let denominator = if delay_den == 0 { 100 } else { delay_den } as u32;
        let duration_ms = (1000 * u32::from(delay_num) / denominator).max(1);
        frames.push(Frame {
          x,
          y,
          width: frame_width,
          height: frame_height,
          duration_ms,
          dispose: body[24].min(2),
          blend: body[25].min(1),
          data: Vec::new(),
        });
        saw_fctl = true;
      },
      b"IDAT" => {
        // When the first `fcTL` precedes the pixel data, this is frame 0's
        // data; otherwise it is a default image the animation never shows.
        if !saw_fctl {
          default_image_first = true;
        }
        idat.extend_from_slice(body);
      },
      b"fdAT" => {
        // The first four bytes repeat the sequence number that `fcTL` carries.
        if body.len() < 4 {
          return Err(invalid("truncated frame data"));
        }
        match frames.last_mut() {
          Some(frame) => frame.data.extend_from_slice(&body[4..]),
          None => return Err(invalid("frame data before a frame control")),
        }
      },
      b"PLTE" => palette = Some(body.to_vec()),
      b"tRNS" => trns = Some(body.to_vec()),
      b"IEND" => break,
      _ => {},
    }

    offset = body_end + 4;  // Skip the CRC.
  }

  if frames.is_empty() {
    return Err(OpenError::Unsupported);
  }
  // A truncated file only carries some of the frames `acTL` promised; decode
  // whatever is complete.
  if !default_image_first {
    frames[0].data = idat;
  }

  // Frames without any data cannot be decoded but should not hide the others.
  frames.retain(|frame| !frame.data.is_empty());
  if frames.is_empty() {
    return Err(OpenError::Unsupported);
  }

  // Only frame 0 can be the whole canvas; the rest are sub-rectangles.
  let has_alpha = color_type == 4 || color_type == 6 || trns.is_some();

  Ok(ApngImage {
    width,
    height,
    bit_depth,
    color_type,
    palette,
    trns,
    frames,
    next_index: 0,
    canvas: vec![0u8; width as usize * height as usize * 4],
    saved: vec![0u8; width as usize * height as usize * 4],
    loop_count,
    has_alpha,
  })
}

impl ApngImage {
  pub fn width(&self) -> u32 {
    self.width
  }

  pub fn height(&self) -> u32 {
    self.height
  }

  pub fn frame_count(&self) -> u32 {
    self.frames.len() as u32
  }

  pub fn frame_duration_ms(&self, frame: u32) -> Option<u32> {
    self.frames.get(frame as usize).map(|frame| frame.duration_ms)
  }

  /// Decode `frame` into `dst` as tightly packed RGBA rows.
  ///
  /// Frames come out composited: each one is the full canvas with the frame
  /// already blended in, and it replaces its predecessor rather than blending
  /// over it.
  pub fn decode_frame(
    &mut self,
    frame: u32,
    dst: &mut [u8],
    row_bytes: usize,
  ) -> Result<(), String> {
    let index = frame as usize;
    if index >= self.frames.len() {
      return Err(format!("frame {frame} of {}", self.frames.len()));
    }
    if index < self.next_index {
      self.rewind();
    }
    while self.next_index <= index {
      self.render(self.next_index)?;
      self.next_index += 1;
    }

    let canvas_stride = self.width as usize * 4;
    if row_bytes < canvas_stride {
      return Err(format!("row stride {row_bytes} < {canvas_stride}"));
    }
    let required = (self.height as usize - 1) * row_bytes + canvas_stride;
    if dst.len() < required {
      return Err(format!("destination holds {} bytes, needed {required}", dst.len()));
    }
    for y in 0..self.height as usize {
      dst[y * row_bytes..y * row_bytes + canvas_stride]
        .copy_from_slice(&self.canvas[y * canvas_stride..(y + 1) * canvas_stride]);
    }
    Ok(())
  }

  fn rewind(&mut self) {
    self.canvas.iter_mut().for_each(|byte| *byte = 0);
    self.next_index = 0;
  }

  fn render(&mut self, index: usize) -> Result<(), String> {
    let (x, y, width, height, dispose, blend) = {
      let frame = &self.frames[index];
      (frame.x, frame.y, frame.width, frame.height, frame.dispose, frame.blend)
    };

    // Settle the previous frame first: the canvas has to be in the state this
    // frame expects before it is drawn.
    if index > 0 {
      let previous = &self.frames[index - 1];
      let (px, py, pw, ph, pdispose) =
        (previous.x, previous.y, previous.width, previous.height, previous.dispose);
      match pdispose {
        1 => {
          // Clear the previous frame's rectangle to transparent black.
          for row in 0..ph as usize {
            let start = ((py as usize + row) * self.width as usize + px as usize) * 4;
            let end = start + pw as usize * 4;
            self.canvas[start..end].iter_mut().for_each(|byte| *byte = 0);
          }
        },
        2 => {
          // Restore the canvas as it was before the previous frame.
          self.canvas.copy_from_slice(&self.saved);
        },
        _ => {},
      }
    }

    if dispose == 2 {
      self.saved.copy_from_slice(&self.canvas);
    }

    let pixels = self.decode_frame_pixels(index)?;
    let frame_stride = width as usize * 4;
    let canvas_stride = self.width as usize * 4;
    for row in 0..height as usize {
      let source = &pixels[row * frame_stride..(row + 1) * frame_stride];
      let start = (y as usize + row) * canvas_stride + x as usize * 4;
      let target = &mut self.canvas[start..start + frame_stride];
      if blend == 1 && index > 0 {
        for (dst, src) in target.chunks_exact_mut(4).zip(source.chunks_exact(4)) {
          let source_alpha = u32::from(src[3]);
          if source_alpha == 255 {
            dst.copy_from_slice(src);
            continue;
          }
          if source_alpha == 0 {
            continue;
          }
          let inverse = 255 - source_alpha;
          for channel in 0..3 {
            let blended = u32::from(src[channel]) * 255
              + u32::from(dst[channel]) * inverse;
            dst[channel] = ((blended + 127) / 255) as u8;
          }
          dst[3] = (source_alpha + u32::from(dst[3]) * inverse / 255) as u8;
        }
      } else {
        target.copy_from_slice(source);
      }
    }
    Ok(())
  }

  /// Decode the sub-image of `index` into tightly packed RGBA.
  fn decode_frame_pixels(&self, index: usize) -> Result<Vec<u8>, String> {
    let frame = &self.frames[index];
    let png = self.synthesize_frame_png(frame);
    let image = png_codec::open(&png).map_err(|error| match error {
      OpenError::Invalid(message) => message,
      OpenError::Unsupported => "apng: frame is not decodable".to_string(),
    })?;
    if image.width != frame.width || image.height != frame.height {
      return Err(format!(
        "apng: frame {} decoded to {}x{}, expected {}x{}",
        index, image.width, image.height, frame.width, frame.height
      ));
    }
    Ok(image.rgba)
  }

  /// Wrap a frame's compressed scanlines in a minimal PNG so the ordinary PNG
  /// decoder can read it.
  fn synthesize_frame_png(&self, frame: &Frame) -> Vec<u8> {
    let mut png = Vec::with_capacity(frame.data.len() + 128);
    png.extend_from_slice(&SIGNATURE);

    let mut header = Vec::with_capacity(13);
    header.extend_from_slice(&frame.width.to_be_bytes());
    header.extend_from_slice(&frame.height.to_be_bytes());
    header.push(self.bit_depth);
    header.push(self.color_type);
    header.extend_from_slice(&[0, 0, 0]);  // Compression, filter and interlace.
    push_chunk(&mut png, b"IHDR", &header);

    if let Some(palette) = &self.palette {
      push_chunk(&mut png, b"PLTE", palette);
    }
    if let Some(trns) = &self.trns {
      push_chunk(&mut png, b"tRNS", trns);
    }
    push_chunk(&mut png, b"IDAT", &frame.data);
    push_chunk(&mut png, b"IEND", &[]);
    png
  }
}

fn push_chunk(out: &mut Vec<u8>, kind: &[u8; 4], body: &[u8]) {
  out.extend_from_slice(&(body.len() as u32).to_be_bytes());
  out.extend_from_slice(kind);
  out.extend_from_slice(body);
  let mut hasher = crc32fast::Hasher::new();
  hasher.update(kind);
  hasher.update(body);
  out.extend_from_slice(&hasher.finalize().to_be_bytes());
}
