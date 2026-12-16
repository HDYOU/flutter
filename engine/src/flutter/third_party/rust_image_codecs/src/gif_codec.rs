// Copyright 2013 The Flutter Authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! GIF decoding on top of [`rusty_gif`], which takes the place of the wuffs GIF
//! decoder Skia ships.
//!
//! Frames are paletted sub-images placed at an offset, with their own disposal
//! method, so they are composited onto a canvas here and handed out as full
//! frames that replace their predecessor. That keeps
//! `flutter::MultiFrameCodec` down to a copy.
//!
//! Disposal to background clears to transparent rather than to the GIF's
//! background colour: the frame is drawn onto whatever the app put behind the
//! image, and a transparent hole is what a viewer expects from an animation
//! with alpha.

use std::io::Cursor;

use rusty_gif::{
    ColorOutput, DecodeOptions, Decoder, DisposalMethod, MemoryLimit, Repeat,
};

use crate::OpenError;

struct FrameMeta {
  left: u32,
  top: u32,
  width: u32,
  height: u32,
  delay_ms: u32,
  dispose: DisposalMethod,
}

pub struct GifImage {
  /// Kept so frames can be decoded again from the start on a random seek.
  data: Vec<u8>,
  width: u32,
  height: u32,
  frames: Vec<FrameMeta>,
  next_index: usize,
  decoder: Option<Decoder<Cursor<Vec<u8>>>>,
  /// The canvas frames are composited onto, 8-bit RGBA.
  canvas: Vec<u8>,
  /// The canvas as it was before the previous frame, for disposal `Previous`.
  saved: Vec<u8>,
  pub loop_count: u32,
  pub has_alpha: bool,
}

fn new_decoder(data: &[u8]) -> Result<Decoder<Cursor<Vec<u8>>>, OpenError> {
  let mut options = DecodeOptions::new();
  options.set_color_output(ColorOutput::RGBA);
  // The engine rejects absurd dimensions before this point, but a GIF can
  // declare a canvas far larger than its frames.
  options.set_memory_limit(MemoryLimit::Bytes(
    std::num::NonZeroU64::new(512 * 1024 * 1024).unwrap(),
  ));
  options
    .read_info(Cursor::new(data.to_vec()))
    .map_err(|error| OpenError::Invalid(format!("gif: {error}")))
}

pub fn open(data: &[u8]) -> Result<GifImage, OpenError> {
  let mut decoder = new_decoder(data)?;
  let width = u32::from(decoder.width());
  let height = u32::from(decoder.height());
  if width == 0 || height == 0 {
    return Err(OpenError::Invalid("gif: zero sized image".to_string()));
  }
  // The GIF loop field counts extra repetitions, so a file saying "one" plays
  // twice; zero, whether spelled `Infinite` or `Finite(0)`, repeats forever.
  // Skia reports the same thing, which keeps animated GIF play counts
  // consistent with the WebP decoder and with `ImageGenerator::GetPlayCount`.
  let loop_count = match decoder.repeat() {
    Repeat::Infinite | Repeat::Finite(0) => 0,
    Repeat::Finite(count) => u32::from(count).saturating_add(1),
  };

  let mut frames = Vec::new();
  let mut has_alpha = false;
  loop {
    let meta = match decoder.next_frame_info() {
      Ok(Some(frame)) => {
        has_alpha |= frame.transparent.is_some();
        FrameMeta {
          left: u32::from(frame.left),
          top: u32::from(frame.top),
          width: u32::from(frame.width),
          height: u32::from(frame.height),
          // The GIF delay is in hundredths of a second; frames claiming zero
          // get the same floor a browser would apply.
          delay_ms: (u32::from(frame.delay) * 10).max(10),
          dispose: frame.dispose,
        }
      },
      Ok(None) => break,
      Err(error) => return Err(OpenError::Invalid(format!("gif: {error}"))),
    };
    if meta.width == 0 || meta.height == 0 {
      continue;
    }
    frames.push(meta);
  }

  if frames.is_empty() {
    return Err(OpenError::Invalid("gif: no frames".to_string()));
  }

  Ok(GifImage {
    data: data.to_vec(),
    width,
    height,
    frames,
    next_index: 0,
    decoder: None,
    canvas: vec![0u8; width as usize * height as usize * 4],
    saved: vec![0u8; width as usize * height as usize * 4],
    loop_count,
    has_alpha,
  })
}

impl GifImage {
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
    self.frames.get(frame as usize).map(|frame| frame.delay_ms)
  }

  /// Decode `frame` into `dst` as tightly packed RGBA rows.
  ///
  /// Frames come out composited: each one is the full canvas with the frame
  /// already drawn in, and it replaces its predecessor rather than blending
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
      self.render_next()?;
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
    self.decoder = None;
    self.next_index = 0;
  }

  /// Decode one more frame from the stream and draw it onto the canvas.
  fn render_next(&mut self) -> Result<(), String> {
    if self.decoder.is_none() {
      self.decoder = Some(new_decoder(&self.data).map_err(|error| match error {
        OpenError::Invalid(message) => message,
        OpenError::Unsupported => "gif: not decodable".to_string(),
      })?);
    }

    let (left, top, width, height, dispose, pixels) = {
      let decoder = self.decoder.as_mut().expect("decoder was just created");
      let frame = decoder
        .read_next_frame()
        .map_err(|error| format!("gif: {error}"))?
        .ok_or_else(|| "gif: frame data is missing".to_string())?;
      (
        u32::from(frame.left),
        u32::from(frame.top),
        u32::from(frame.width),
        u32::from(frame.height),
        frame.dispose,
        frame.buffer.to_vec(),
      )
    };

    // Settle the previous frame first so this frame sees the canvas it expects.
    if self.next_index > 0 {
      let previous = &self.frames[self.next_index - 1];
      match previous.dispose {
        DisposalMethod::Background => self.clear_rect(previous.left, previous.top, previous.width, previous.height),
        DisposalMethod::Previous => self.canvas.copy_from_slice(&self.saved),
        DisposalMethod::Any | DisposalMethod::Keep => {},
      }
    }

    if matches!(dispose, DisposalMethod::Previous) {
      self.saved.copy_from_slice(&self.canvas);
    }

    let canvas_stride = self.width as usize * 4;
    let frame_stride = width as usize * 4;
    if pixels.len() < frame_stride * height as usize {
      return Err("gif: truncated frame".to_string());
    }
    for row in 0..height as usize {
      let canvas_y = top as usize + row;
      if canvas_y >= self.height as usize {
        break;
      }
      let source = &pixels[row * frame_stride..(row + 1) * frame_stride];
      for column in 0..width as usize {
        let canvas_x = left as usize + column;
        if canvas_x >= self.width as usize {
          break;
        }
        let pixel = &source[column * 4..column * 4 + 4];
        // A GIF frame is either fully transparent or fully opaque per pixel, and
        // transparent pixels leave what is already on the canvas untouched.
        if pixel[3] == 0 {
          continue;
        }
        let target = canvas_y * canvas_stride + canvas_x * 4;
        self.canvas[target..target + 4].copy_from_slice(pixel);
      }
    }
    Ok(())
  }

  fn clear_rect(&mut self, left: u32, top: u32, width: u32, height: u32) {
    let canvas_stride = self.width as usize * 4;
    for row in 0..height as usize {
      let y = top as usize + row;
      if y >= self.height as usize {
        break;
      }
      let start = y * canvas_stride + left as usize * 4;
      let end = start + width as usize * 4;
      if end > (y + 1) * canvas_stride {
        continue;
      }
      self.canvas[start..end].iter_mut().for_each(|byte| *byte = 0);
    }
  }
}
