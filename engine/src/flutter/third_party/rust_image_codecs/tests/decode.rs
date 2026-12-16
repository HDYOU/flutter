// Copyright 2013 The Flutter Authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! End to end tests over real files, one per container this crate replaces.

use flutter_image_codecs::{
  decode_rgba, flutter_image_codec_detect, flutter_image_decoder_create,
  flutter_image_decoder_decode, flutter_image_decoder_destroy,
  flutter_image_codec_encode_png, flutter_image_codec_free_buffer,
  flutter_image_decoder_frame_info, flutter_image_decoder_icc_profile, Format,
  ImageDecoder, OpenError, FORMAT_GIF, FORMAT_ICO, FORMAT_JPEG, FORMAT_PNG,
  FORMAT_WEBP,
};

const PNG: &[u8] = include_bytes!("fixtures/alpha_rgba.png");
const JPEG: &[u8] = include_bytes!("fixtures/gradient.jpg");
const STILL_WEBP: &[u8] = include_bytes!("fixtures/still.webp");
const ANIMATED_WEBP: &[u8] = include_bytes!("fixtures/animated.webp");
const PNG_WITH_ICC: &[u8] = include_bytes!("fixtures/srgb_icc.png");
const JPEG_WITH_ICC: &[u8] = include_bytes!("fixtures/srgb_icc.jpg");
const PNG_16_BIT: &[u8] = include_bytes!("fixtures/gray16.png");
const ANIMATED_GIF: &[u8] = include_bytes!("fixtures/animated.gif");
const DISPOSAL_GIF: &[u8] = include_bytes!("fixtures/disposal.gif");
const ANIMATED_PNG: &[u8] = include_bytes!("fixtures/animated.png");
const APNG_OPS: &[u8] = include_bytes!("fixtures/animated_ops.png");
const ICO_DIB: &[u8] = include_bytes!("fixtures/icon32.ico");
const ICO_PNG: &[u8] = include_bytes!("fixtures/icon256.ico");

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
  assert_eq!(Format::detect(PNG), Format::Png);
  assert_eq!(Format::detect(JPEG), Format::Jpeg);
  assert_eq!(Format::detect(STILL_WEBP), Format::Webp);
  assert_eq!(Format::detect(ANIMATED_GIF), Format::Gif);

  assert!(matches!(
    ImageDecoder::open(b"BM\x00\x00\x00"),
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
fn sixteen_bit_pngs_are_narrowed_to_eight_bits() {
  // The ABI carries eight bits per channel, so 16-bit samples are stripped to
  // their high byte. Skia would hand the engine F16 for these; that is the one
  // place where this replacement is lossier, and it must still decode.
  let mut decoder = ImageDecoder::open(PNG_16_BIT).expect("16-bit png opens");
  assert_eq!(decoder.info().width, 4);
  assert_eq!(decoder.info().height, 3);
  let mut pixels = vec![0u8; 4 * 3 * 4];
  decoder.decode(0, &mut pixels, 16).expect("decodes");
  // 40000 >> 8 == 156.
  assert_eq!(&pixels[0..4], &[156, 156, 156, 255]);
}

#[test]
fn icons_decode_from_dib_and_png_entries() {
  // A DIB entry: opaque red field, a green square, and a transparent hole that
  // only the AND mask can express.
  let mut dib = ImageDecoder::open(ICO_DIB).expect("dib icon opens");
  assert_eq!(dib.info().width, 32);
  assert_eq!(dib.info().height, 32);
  assert_eq!(dib.info().format, FORMAT_ICO);
  assert_eq!(dib.info().has_alpha, 1);
  let mut pixels = vec![0u8; 32 * 32 * 4];
  dib.decode(0, &mut pixels, 32 * 4).expect("decodes");
  let at = |x: usize, y: usize| &pixels[(y * 32 + x) * 4..(y * 32 + x) * 4 + 4];
  assert_eq!(at(0, 0), &[255, 0, 0, 255]);
  assert_eq!(at(10, 10), &[0, 255, 0, 255]);
  assert_eq!(at(16, 16), &[0, 0, 0, 0]);

  // A PNG entry inside the container takes the PNG path.
  let mut png = ImageDecoder::open(ICO_PNG).expect("png icon opens");
  assert_eq!(png.info().width, 256);
  assert_eq!(png.info().height, 256);
  let mut pixels = vec![0u8; 256 * 256 * 4];
  png.decode(0, &mut pixels, 256 * 4).expect("decodes");
  assert_eq!(&pixels[0..4], &[10, 20, 30, 255]);
}

#[test]
fn animated_png_reports_frames_and_durations() {
  let mut decoder = ImageDecoder::open(ANIMATED_PNG).expect("apng opens");
  assert_eq!(decoder.info().width, 6);
  assert_eq!(decoder.info().height, 6);
  assert_eq!(decoder.info().frame_count, 3);
  // A loop count of zero means "forever".
  assert_eq!(decoder.info().loop_count, 0);
  assert_eq!(decoder.info().format, FORMAT_PNG);

  for (frame, colour) in [0u32, 1, 2].iter().enumerate().map(|(i, f)| (*f, i)) {
    let _ = (frame, colour);
  }
  let durations: Vec<u32> = (0..3)
    .map(|frame| {
      let info = decoder.frame_info(frame).expect("frame info");
      assert_eq!(info.width, 6);
      assert_eq!(info.height, 6);
      // The engine must replace the canvas rather than blend onto it.
      assert_eq!(info.dispose_to_background, 0);
      assert_eq!(info.no_blend, 1);
      info.duration_ms
    })
    .collect();
  assert_eq!(durations, vec![100, 200, 50]);

  let expected = [[255u8, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]];
  let mut pixels = vec![0u8; 6 * 6 * 4];
  for frame in 0..3u32 {
    decoder.decode(frame, &mut pixels, 24).expect("decodes");
    assert_eq!(&pixels[0..4], &expected[frame as usize]);
  }
}

#[test]
fn apng_composites_sub_rectangles_and_disposal() {
  // Four frames: a red canvas, a half transparent green square blended on top,
  // a blue square that disposes to background, then a white square.
  let mut decoder = ImageDecoder::open(APNG_OPS).expect("apng opens");
  assert_eq!(decoder.info().frame_count, 4);
  assert_eq!(decoder.info().has_alpha, 1);

  let mut pixels = vec![0u8; 4 * 4 * 4];
  let at = |pixels: &Vec<u8>, x: usize, y: usize| {
    pixels[(y * 4 + x) * 4..(y * 4 + x) * 4 + 4].to_vec()
  };

  decoder.decode(0, &mut pixels, 16).expect("decodes");
  assert_eq!(at(&pixels, 0, 0), vec![255, 0, 0, 255]);

  decoder.decode(1, &mut pixels, 16).expect("decodes");
  assert_eq!(at(&pixels, 1, 1), vec![127, 255, 0, 255]);
  assert_eq!(at(&pixels, 0, 0), vec![255, 0, 0, 255]);

  decoder.decode(2, &mut pixels, 16).expect("decodes");
  assert_eq!(at(&pixels, 3, 3), vec![0, 0, 255, 255]);
  assert_eq!(at(&pixels, 1, 1), vec![127, 255, 0, 255]);

  // Frame 2 disposes to background, so the blue square is gone in frame 3.
  decoder.decode(3, &mut pixels, 16).expect("decodes");
  assert_eq!(at(&pixels, 0, 0), vec![255, 255, 255, 255]);
  assert_eq!(at(&pixels, 3, 3), vec![0, 0, 0, 0]);
  assert_eq!(at(&pixels, 2, 1), vec![127, 255, 0, 255]);

  // A frame before the current one rewinds and composites again.
  decoder.decode(1, &mut pixels, 16).expect("decodes");
  assert_eq!(at(&pixels, 3, 3), vec![255, 0, 0, 255]);
  assert_eq!(at(&pixels, 1, 1), vec![127, 255, 0, 255]);

  assert_eq!(decoder.frame_info(2).expect("frame info").duration_ms, 300);
}

#[test]
fn gif_reports_frames_and_durations() {
  let mut decoder = ImageDecoder::open(ANIMATED_GIF).expect("gif opens");
  assert_eq!(decoder.info().width, 6);
  assert_eq!(decoder.info().height, 6);
  assert_eq!(decoder.info().frame_count, 3);
  assert_eq!(decoder.info().loop_count, 0);
  assert_eq!(decoder.info().format, FORMAT_GIF);

  let durations: Vec<u32> = (0..3)
    .map(|frame| {
      let info = decoder.frame_info(frame).expect("frame info");
      assert_eq!(info.width, 6);
      assert_eq!(info.height, 6);
      assert_eq!(info.dispose_to_background, 0);
      assert_eq!(info.no_blend, 1);
      info.duration_ms
    })
    .collect();
  assert_eq!(durations, vec![100, 200, 50]);

  let expected = [[255u8, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]];
  let mut pixels = vec![0u8; 6 * 6 * 4];
  for frame in 0..3u32 {
    decoder.decode(frame, &mut pixels, 24).expect("decodes");
    assert_eq!(&pixels[0..4], &expected[frame as usize]);
  }
}

#[test]
fn gif_composites_disposal_and_transparency() {
  // A red canvas, a green square that disposes to background, then a blue
  // square. The second frame covers the whole canvas, so disposing it to
  // background clears everything drawn before the third frame.
  let mut decoder = ImageDecoder::open(DISPOSAL_GIF).expect("gif opens");
  assert_eq!(decoder.info().frame_count, 3);
  assert_eq!(decoder.info().has_alpha, 1);
  assert_eq!(decoder.frame_info(2).expect("frame info").duration_ms, 300);

  let mut pixels = vec![0u8; 4 * 4 * 4];
  let at = |pixels: &Vec<u8>, x: usize, y: usize| {
    pixels[(y * 4 + x) * 4..(y * 4 + x) * 4 + 4].to_vec()
  };

  decoder.decode(0, &mut pixels, 16).expect("decodes");
  assert_eq!(at(&pixels, 0, 0), vec![255, 0, 0, 255]);
  assert_eq!(at(&pixels, 3, 3), vec![255, 0, 0, 255]);

  decoder.decode(1, &mut pixels, 16).expect("decodes");
  assert_eq!(at(&pixels, 1, 1), vec![0, 255, 0, 255]);
  assert_eq!(at(&pixels, 0, 0), vec![255, 0, 0, 255]);

  decoder.decode(2, &mut pixels, 16).expect("decodes");
  assertEquals(&at(&pixels, 0, 0), &[0, 0, 255, 255]);
  assertEquals(&at(&pixels, 1, 1), &[0, 0, 255, 255]);
  // The second frame's rectangle was disposed to background, and that
  // rectangle is the whole canvas.
  assertEquals(&at(&pixels, 2, 1), &[0, 0, 0, 0]);
  assertEquals(&at(&pixels, 2, 2), &[0, 0, 0, 0]);
  assertEquals(&at(&pixels, 3, 1), &[0, 0, 0, 0]);
  assertEquals(&at(&pixels, 0, 3), &[0, 0, 0, 0]);

  // Seeking backwards rebuilds the animation from the start.
  decoder.decode(1, &mut pixels, 16).expect("decodes");
  assertEquals(&at(&pixels, 1, 1), &[0, 255, 0, 255]);
  assertEquals(&at(&pixels, 2, 2), &[0, 255, 0, 255]);
  assertEquals(&at(&pixels, 3, 3), &[255, 0, 0, 255]);
}

// Mirrors ImageDecoderTest.VerifyCodecRepeatCountsForGifAndWebPAreConsistent
// WithLoopCounts, which asserts the engine reports a play count of two for both
// fixtures.
#[test]
fn gif_loop_count_matches_the_webp_fixture() {
  let gif = std::fs::read(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../lib/ui/fixtures/hello_loop_2.gif"
  ))
  .expect("gif fixture");
  let webp = std::fs::read(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../lib/ui/fixtures/hello_loop_2.webp"
  ))
  .expect("webp fixture");

  let gif_decoder = ImageDecoder::open(&gif).expect("gif opens");
  let webp_decoder = ImageDecoder::open(&webp).expect("webp opens");
  assert!(gif_decoder.info().frame_count > 1);
  assert_eq!(gif_decoder.info().loop_count, 2);
  assert_eq!(webp_decoder.info().loop_count, gif_decoder.info().loop_count);
}

fn assertEquals(actual: &[u8], expected: &[u8]) {
  assert_eq!(actual, expected);
}

#[test]
fn png_encoding_round_trips() {
  // 3x2: opaque red, half transparent green, transparent black, then white.
  let pixels: [u8; 24] = [
    255, 0, 0, 255, 0, 255, 0, 128, 0, 0, 0, 0, //
    255, 255, 255, 255, 0, 0, 255, 255, 9, 8, 7, 42,
  ];
  let encoded = decode_png(png_encode_pixels(&pixels, 3, 2)).expect("round trips");
  assert_eq!(encoded, pixels);
}

/// Encode through the C ABI, returning the PNG bytes.
fn png_encode_pixels(rgba: &[u8], width: u32, height: u32) -> Vec<u8> {
  let row_bytes = width as usize * 4;
  let mut len = 0usize;
  let data = unsafe {
    flutter_image_codec_encode_png(rgba.as_ptr(), width, height, row_bytes, &mut len)
  };
  assert!(!data.is_null(), "encoding failed");
  let bytes = unsafe { std::slice::from_raw_parts(data, len) }.to_vec();
  unsafe { flutter_image_codec_free_buffer(data, len) };
  bytes
}

/// Decode a PNG with this crate, asserting the pixels match `rgba`.
fn decode_png(bytes: Vec<u8>) -> Result<Vec<u8>, String> {
  let mut decoder = ImageDecoder::open(&bytes).map_err(|error| format!("{error:?}"))?;
  let info = decoder.info();
  let row_bytes = info.width as usize * 4;
  let mut pixels = vec![0u8; row_bytes * info.height as usize];
  decoder.decode(0, &mut pixels, row_bytes)?;
  Ok(pixels)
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
