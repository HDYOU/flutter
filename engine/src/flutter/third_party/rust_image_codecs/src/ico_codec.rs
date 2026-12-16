// Copyright 2013 The Flutter Authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! ICO container decoding.
//!
//! Skia decodes `.ico` files with `SkIcoCodec`, which is built as part of the
//! libpng decode target because an entry may embed a PNG stream. With libpng
//! gone from the engine, this module keeps the format working: the largest
//! entry of the directory is decoded, either as an embedded PNG or as a DIB
//! (a `BITMAPINFOHEADER` plus bottom-up pixels and a 1-bit AND mask).
//!
//! Skia exposes every directory entry as its own frame; here one entry is
//! picked so that a single frame is reported, which is what an icon needs when
//! it is scaled by the engine anyway.

use crate::png_codec;
use crate::OpenError;

const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

/// A decoded icon.
pub struct IcoImage {
  pub width: u32,
  pub height: u32,
  pub rgba: Vec<u8>,
  pub has_alpha: bool,
  pub icc: Vec<u8>,
}

struct Entry {
  width: u32,
  height: u32,
  bit_count: u16,
  size: usize,
  offset: usize,
  embeds_png: bool,
}

impl Entry {
  /// Icons carry the same artwork at several sizes; prefer the biggest one,
  /// then the deepest pixel format, then an embedded PNG (which keeps its own
  /// alpha channel).
  fn is_better_than(&self, other: &Entry) -> bool {
    let area = u64::from(self.width) * u64::from(self.height);
    let other_area = u64::from(other.width) * u64::from(other.height);
    (area, self.bit_count, self.embeds_png) > (other_area, other.bit_count, other.embeds_png)
  }
}

/// Open an ICO image.
pub fn open(data: &[u8]) -> Result<IcoImage, OpenError> {
  if data.len() < 6 {
    return Err(OpenError::Invalid("truncated ICO header".to_string()));
  }
  // The directory type is 1 for icons and 2 for cursors, which carry an extra
  // hotspot field and are not images the engine loads.
  let kind = u16::from_le_bytes([data[2], data[3]]);
  if kind != 1 {
    return Err(OpenError::Invalid(format!("unsupported ICO type {kind}")));
  }
  let count = u16::from_le_bytes([data[4], data[5]]) as usize;
  if count == 0 {
    return Err(OpenError::Invalid("ICO has no entries".to_string()));
  }

  let mut best: Option<Entry> = None;
  for index in 0..count {
    let base = 6 + index * 16;
    if data.len() < base + 16 {
      return Err(OpenError::Invalid("truncated ICO directory".to_string()));
    }
    let entry = &data[base..base + 16];
    // A zero dimension means 256.
    let width = u32::from(if entry[0] == 0 { 256 } else { u16::from(entry[0]) });
    let height = u32::from(if entry[1] == 0 { 256 } else { u16::from(entry[1]) });
    let bit_count = u16::from_le_bytes([entry[6], entry[7]]);
    let size = u32::from_le_bytes([entry[8], entry[9], entry[10], entry[11]]) as usize;
    let offset = u32::from_le_bytes([entry[12], entry[13], entry[14], entry[15]]) as usize;
    if size == 0 {
      continue;
    }
    // Entries that point outside the buffer are skipped rather than rejected,
    // so one damaged entry does not hide the others.
    match offset.checked_add(size) {
      Some(end) if end <= data.len() => {},
      _ => continue,
    }
    let embeds_png = data[offset..].starts_with(&PNG_SIGNATURE);
    let candidate = Entry { width, height, bit_count, size, offset, embeds_png };
    best = Some(match best {
      None => candidate,
      Some(current) if candidate.is_better_than(&current) => candidate,
      Some(current) => current,
    });
  }

  let best = best.ok_or_else(|| OpenError::Invalid("ICO has no usable entry".to_string()))?;
  let payload = &data[best.offset..best.offset + best.size];

  if best.embeds_png {
    let png = png_codec::open(payload)?;
    return Ok(IcoImage {
      width: png.width,
      height: png.height,
      rgba: png.rgba,
      has_alpha: png.has_alpha,
      icc: png.icc,
    });
  }

  decode_dib(payload)
}

fn decode_dib(dib: &[u8]) -> Result<IcoImage, OpenError> {
  let invalid = |message: &str| OpenError::Invalid(format!("ICO bitmap: {message}"));

  if dib.len() < 40 {
    return Err(invalid("truncated header"));
  }
  let header_size = u32::from_le_bytes([dib[0], dib[1], dib[2], dib[3]]) as usize;
  if header_size < 40 || header_size > dib.len() {
    return Err(invalid("unexpected header size"));
  }
  let stored_width = i32::from_le_bytes([dib[4], dib[5], dib[6], dib[7]]);
  let stored_height = i32::from_le_bytes([dib[8], dib[9], dib[10], dib[11]]);
  // The stored height covers the XOR pixels and the AND mask stacked on top of
  // each other, so the real height is half of it.
  if stored_width <= 0 || stored_height == 0 || stored_height % 2 != 0 {
    return Err(invalid("unexpected dimensions"));
  }
  let width = stored_width as usize;
  let height = (stored_height.unsigned_abs() as usize) / 2;
  let bottom_up = stored_height > 0;

  let bit_count = u16::from_le_bytes([dib[14], dib[15]]);
  let compression = u32::from_le_bytes([dib[16], dib[17], dib[18], dib[19]]);
  if compression != 0 {
    return Err(invalid("compressed bitmaps are not supported"));
  }
  if !matches!(bit_count, 1 | 4 | 8 | 24 | 32) {
    return Err(invalid("unsupported bit depth"));
  }

  let palette_entries = if bit_count <= 8 {
    let used = u32::from_le_bytes([dib[32], dib[33], dib[34], dib[35]]) as usize;
    if used == 0 {
      1usize << bit_count
    } else {
      used
    }
  } else {
    0
  };
  let palette_offset = header_size;
  let pixels_offset = palette_offset + palette_entries * 4;
  // DIB rows are padded to a four byte boundary.
  let xor_stride = ((width * bit_count as usize + 31) / 32) * 4;
  let mask_stride = ((width + 31) / 32) * 4;
  let mask_offset = pixels_offset + xor_stride * height;

  if dib.len() < pixels_offset + xor_stride * height {
    return Err(invalid("truncated pixels"));
  }
  if dib.len() < palette_offset + palette_entries * 4 {
    return Err(invalid("truncated palette"));
  }
  // The mask is the only source of transparency for depths below 32 bits, so a
  // missing mask is treated as "everything opaque".
  let mask: Option<&[u8]> = if dib.len() >= mask_offset + mask_stride * height {
    Some(&dib[mask_offset..])
  } else {
    None
  };

  let mut palette = [[0u8; 4]; 256];
  for index in 0..palette_entries.min(256) {
    let entry = &dib[palette_offset + index * 4..palette_offset + index * 4 + 4];
    // Stored as B, G, R, reserved.
    palette[index] = [entry[2], entry[1], entry[0], 255];
  }

  // 32 bit icons often leave the alpha channel of legacy artwork at zero, in
  // which case the AND mask is the real transparency and has to be used
  // instead.
  let mut use_stored_alpha = false;
  if bit_count == 32 {
    for y in 0..height {
      let row = &dib[pixels_offset + y * xor_stride..][..xor_stride];
      if row.chunks_exact(4).any(|pixel| pixel[3] != 0) {
        use_stored_alpha = true;
        break;
      }
    }
  }

  let mut rgba = vec![0u8; width * height * 4];
  let mut has_alpha = false;
  for y in 0..height {
    let source_y = if bottom_up { height - 1 - y } else { y };
    let row = &dib[pixels_offset + source_y * xor_stride..][..xor_stride];
    let mask_row = mask.map(|mask| {
      let start = if bottom_up { (height - 1 - y) * mask_stride } else { y * mask_stride };
      &mask[start..start + mask_stride]
    });
    let out = &mut rgba[y * width * 4..(y + 1) * width * 4];

    for x in 0..width {
      let (r, g, b, stored_alpha) = match bit_count {
        32 => {
          let pixel = &row[x * 4..x * 4 + 4];
          (pixel[2], pixel[1], pixel[0], pixel[3])
        },
        24 => {
          let pixel = &row[x * 3..x * 3 + 3];
          (pixel[2], pixel[1], pixel[0], 255)
        },
        depth => {
          let index = match depth {
            8 => row[x],
            4 => (row[x / 2] >> (4 * (1 - x % 2))) & 0x0f,
            _ => (row[x / 8] >> (7 - x % 8)) & 0x01,
          };
          let entry = palette[index as usize];
          (entry[0], entry[1], entry[2], 255)
        },
      };

      let masked_out = mask_row
        .map(|mask_row| mask_row[x / 8] & (0x80 >> (x % 8)) != 0)
        .unwrap_or(false);
      let alpha = if bit_count == 32 && use_stored_alpha {
        if stored_alpha == 0 && masked_out { 0 } else { stored_alpha }
      } else if masked_out {
        0
      } else {
        255
      };
      if alpha != 255 {
        has_alpha = true;
      }

      let offset = x * 4;
      out[offset] = r;
      out[offset + 1] = g;
      out[offset + 2] = b;
      out[offset + 3] = alpha;
    }
  }

  Ok(IcoImage {
    width: width as u32,
    height: height as u32,
    rgba,
    has_alpha,
    icc: Vec::new(),
  })
}
