// Copyright 2013 The Flutter Authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! End to end tests over real files, one per container this crate replaces.

use flutter_image_codecs::{
  decode_rgba, flutter_image_codec_detect, flutter_image_decoder_create,
  flutter_image_decoder_decode, flutter_image_decoder_destroy,
  flutter_image_decoder_frame_info, flutter_image_decoder_icc_profile, Format,
  ImageDecoder, OpenError, FORMAT_JPEG, FORMAT_PNG, FORMAT_WEBP,
};

const PNG: &[u8] = include_bytes!("fixtures/alpha_rgba.png");
const JPEG: &[u8] = include_bytes!("fixtures/gradient.jpg");
const STILL_WEBP: &[u8] = include_bytes!("fixtures/still.webp");
const ANIMATED_WEBP: &[u8] = include_bytes!("fixtures/animated.webp");
const PNG_WITH_ICC: &[u8] = include_bytes!("fixtures/srgb_icc.png");
const JPEG_WITH_ICC: &[u8] = include_bytes!("fixtures/srgb_icc.jpg");
const PNG_16_BIT: &[u8] = include_bytes!("fixtures/gray16.png");

#[test]
fn png_decodes_to_rgba() {
  let (width, height, rgba) = decode_rgba(PNG).expect("png decodes");
  assert_eq!((width, height), (4, 3));
  assert_eq!(rgba.len(), 4 * 3 * 4);
  // Top left pixel is opaque red.
  assert_eq!(&rgba[0..4], &[255, 0, 0, 255]);
  // Transparency survives: pixel 1 is half transparent, pixel 2 fully so.
  assert_eq!(&rgba[4..8], &[0, 255, 0, 128]);
  assert_eq!(rgba[11], 0);
  // Bottom right white pixel of the last row.
  assert_eq!(&rgba[11 * 4..11 * 4 + 4], &[255, 255, 255, 255]);
}

#[test]
fn jpeg_decodes_to_rgba() {
  let (width, height, rgba) = decode_rgba(JPEG).expect("jpeg decodes");
  assert_eq!((width, height), (8, 6));
  assert_eq!(rgba.len(), 8 * 6 * 4);
  // Fully opaque, as JPEG has no alpha channel.
  assert!(rgba.chunks(4).all(|pixel| pixel[3] == 255));
}

#[test]
fn still_webp_decodes_to_rgba() {
  let (width, height, rgba) = decode_rgba(STILL_WEBP).expect("webp decodes");
  assert_eq!((width, height), (5, 4));
  assert_eq!(&rgba[0..4], &[10, 20, 30, 255]);
}

#[test]
fn animated_webp_reports_frames_and_durations() {
  let mut decoder = ImageDecoder::open(ANIMATED_WEBP).expect("animated webp opens");
  let info = decoder.info();
  assert_eq!(info.format, FORMAT_WEBP);
  assert_eq!((info.width, info.height), (6, 6));
  assert_eq!(info.frame_count, 3);

  let durations: Vec<u32> = (0..3).map(|index| decoder.frame_info(index).unwrap().duration_ms).collect();
  assert_eq!(durations, vec![100, 200, 50]);

  // Composited frames always cover the canvas and replace their predecessor.
  let frame_info = decoder.frame_info(1).unwrap();
  assert_eq!((frame_info.width, frame_info.height), (6, 6));
  assert_eq!((frame_info.pos_x, frame_info.pos_y), (0, 0));
  assert_eq!(frame_info.no_blend, 1);
  assert_eq!(frame_info.dispose_to_background, 0);

  // Every frame decodes, including out of order requests (which rewind).
  let mut rgba = vec![0u8; 6 * 6 * 4];
  for frame in [2u32, 0, 1] {
    decoder.decode(frame, &mut rgba, 6 * 4).expect("frame decodes");
  }
  assert!(decoder.frame_info(3).is_err());
}

#[test]
fn container_sniffing_matches_the_decoders() {
  assert_eq!(Format::detect(PNG), Format::Png);  assert_eq!(Format::detect(JPEG), Format::Jpeg);
  assert_eq!(Format::detect(STILL_WEBP), Format::Webp);

  assert!(matches!(
    ImageDecoder::open(b"GIF89a\x00\x00\x00"),
    Err(OpenError::Unsupported)
  ));
  assert!(matches!(ImageDecoder::open(b"\x89PNG\r\n\x1a\nrubbish"), Err(OpenError::Invalid(_))));
}

#[test]
fn row_stride_and_short_buffers_are_checked() {
  let mut decoder = ImageDecoder::open(PNG).unwrap();
  // A destination narrower than the image is refused rather than overrunning.
  let mut tight = vec![0u8; 4 * 3 * 4];
  assert!(decoder.decode(0, &mut tight, 4 * 3).is_err());

  // A padded stride is honoured row by row.
  let row_bytes = 4 * 4 + 8;
  let mut padded = vec![0u8; row_bytes * 3];
  decoder.decode(0, &mut padded, row_bytes).expect("padded decode");
  assert_eq!(&padded[0..4], &[255, 0, 0, 255]);
  // Padding bytes are left untouched.
  assert_eq!(&padded[16..24], &[0u8; 8]);
}

#[test]
fn embedded_color_profiles_are_exposed() {
  // Impeller picks SDR, extended range or HDR from the colour space attached to
  // the decoded image, so a profile must not be dropped.
  let png = ImageDecoder::open(PNG_WITH_ICC).expect("png with icc opens");
  assert!(png.icc_profile().len() > 100, "expected an ICC profile");

  let jpeg = ImageDecoder::open(JPEG_WITH_ICC).expect("jpeg with icc opens");
  assert!(jpeg.icc_profile().len() > 100, "expected an ICC profile");

  // Images without a profile report none, leaving the caller on sRGB.
  let plain = ImageDecoder::open(JPEG).expect("plain jpeg opens");
  assert!(plain.icc_profile().is_empty());
}

#[test]
fn sixteen_bit_pngs_are_declined() {
  // Skia decodes these to F16 so extended range content is not clipped; the
  // 8-bit path here must not silently take over.
  assert!(matches!(ImageDecoder::open(PNG_16_BIT), Err(OpenError::Unsupported)));
}

#[test]
fn c_abi_round_trips() {
  unsafe {
    assert_eq!(flutter_image_codec_detect(PNG.as_ptr(), PNG.len()), FORMAT_PNG);
    assert_eq!(flutter_image_codec_detect(JPEG.as_ptr(), JPEG.len()), FORMAT_JPEG);
    assert_eq!(
      flutter_image_codec_detect(STILL_WEBP.as_ptr(), STILL_WEBP.len()),
      FORMAT_WEBP
    );

    let mut info = flutter_image_codecs::FlutterImageCodecInfo::default();
    let decoder = flutter_image_decoder_create(PNG.as_ptr(), PNG.len(), &mut info);
    assert!(!decoder.is_null());
    assert_eq!((info.width, info.height), (4, 3));
    assert_eq!(info.format, FORMAT_PNG);

    let mut frame_info = flutter_image_codecs::FlutterImageFrameInfo::default();
    assert_eq!(flutter_image_decoder_frame_info(decoder, 0, &mut frame_info), 0);
    assert_eq!(frame_info.width, 4);

    let mut rgba = vec![0u8; 4 * 3 * 4];
    assert_eq!(
      flutter_image_decoder_decode(decoder, 0, rgba.as_mut_ptr(), rgba.len(), 4 * 4),
      0
    );
    assert_eq!(&rgba[0..4], &[255, 0, 0, 255]);

    let mut icc_length = 0usize;
    assert!(flutter_image_decoder_icc_profile(decoder, &mut icc_length).is_null());
    assert_eq!(icc_length, 0);

    flutter_image_decoder_destroy(decoder);

    // The profile of an image that has one is reachable through the ABI too.
    let icc_decoder = flutter_image_decoder_create(PNG_WITH_ICC.as_ptr(), PNG_WITH_ICC.len(), std::ptr::null_mut());
    assert!(!icc_decoder.is_null());
    let mut icc_length = 0usize;
    let icc = flutter_image_decoder_icc_profile(icc_decoder, &mut icc_length);
    assert!(!icc.is_null());
    assert!(icc_length > 100);
    flutter_image_decoder_destroy(icc_decoder);

    // Garbage is rejected, and a null pointer is never dereferenced.
    assert!(flutter_image_decoder_create(b"nope".as_ptr(), 4, std::ptr::null_mut()).is_null());
    flutter_image_decoder_destroy(std::ptr::null_mut());
  }
}
