// Copyright 2013 The Flutter Authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Container sniffing, mirroring the checks Skia performs before it hands a
//! buffer to a specific codec.

/// The image containers this crate decodes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
  Unknown,
  Png,
  Jpeg,
  Webp,
  Ico,
  Gif,
}

impl Format {
  /// Sniff the container from the leading bytes of `data`.
  pub fn detect(data: &[u8]) -> Format {
    detect(data)
  }

  /// The value the C ABI uses for this format.
  pub fn as_c_int(self) -> i32 {
    match self {
      Format::Unknown => super::FORMAT_UNKNOWN,
      Format::Png => super::FORMAT_PNG,
      Format::Jpeg => super::FORMAT_JPEG,
      Format::Webp => super::FORMAT_WEBP,
      Format::Ico => super::FORMAT_ICO,
      Format::Gif => super::FORMAT_GIF,
    }
  }
}

/// Sniff the container from the leading bytes of `data`.
///
/// The signatures are the ones libpng, libjpeg-turbo, libwebp, Skia's ICO codec
/// and wuffs used to look for, so a file is routed to the same decoder it used
/// to reach.
pub fn detect(data: &[u8]) -> Format {
  // `\x89PNG\r\n\x1a\n`.
  if data.len() >= 8 && data[..8] == [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a] {
    return Format::Png;
  }

  // `\xFF\xD8\xFF`, a JPEG SOI marker followed by the first marker's prefix.
  if data.len() >= 3 && data[..3] == [0xff, 0xd8, 0xff] {
    return Format::Jpeg;
  }

  // `RIFF....WEBP`.
  if data.len() >= 12 && &data[0..4] == b"RIFF" && &data[8..12] == b"WEBP" {
    return Format::Webp;
  }

  // `GIF87a` or `GIF89a`.
  if data.len() >= 6 && (&data[0..6] == b"GIF87a" || &data[0..6] == b"GIF89a") {
    return Format::Gif;
  }

  // `\x00\x00\x01\x00`: an icon directory. Cursors share the layout with a
  // type of 2 and are not images the engine loads.
  if data.len() >= 4 && data[..4] == [0x00, 0x00, 0x01, 0x00] {
    return Format::Ico;
  }

  Format::Unknown
}

#[cfg(test)]
mod test {
  use super::*;

  #[test]
  fn detects_the_three_containers() {
    assert_eq!(detect(b"\x89PNG\r\n\x1a\n\x00\x00"), Format::Png);
    assert_eq!(detect(b"\xff\xd8\xff\xe0"), Format::Jpeg);
    assert_eq!(detect(b"RIFF\x00\x00\x00\x00WEBPVP8 "), Format::Webp);
    assert_eq!(detect(b"\x00\x00\x01\x00\x01\x00"), Format::Ico);
    assert_eq!(detect(b"GIF89a\x01\x00"), Format::Gif);
    assert_eq!(detect(b"GIF88a"), Format::Unknown);
    assert_eq!(detect(b"\x89PN"), Format::Unknown);
    assert_eq!(detect(b""), Format::Unknown);
  }
}
