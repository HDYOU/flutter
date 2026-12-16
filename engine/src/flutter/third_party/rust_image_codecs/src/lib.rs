// Copyright 2013 The Flutter Authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Memory safe replacements for the C image decoding libraries the Flutter
//! engine used to ship:
//!
//! * WebP: [`wpd`](https://github.com/halidecx/wpd) replaces libwebp.
//! * JPEG: `libjpeg-turbo-rs` replaces libjpeg-turbo.
//! * PNG: the `image-png` crate (`png` on crates.io) replaces libpng, both for
//!   decoding and for the encoding the engine still needs.
//! * ICO: decoded here as well, because Skia's ICO codec is built on libpng.
//! * APNG: decoded here as well, because the engine's APNG support drives
//!   Skia's PNG codec directly.
//! * GIF: [`rusty_gif`] replaces the wuffs decoder Skia ships.
//!
//! Everything is decoded to 8-bit, unpremultiplied RGBA. The C ABI in
//! `include/flutter_image_codecs.h` is what `flutter::RustImageGenerator`
//! calls; the Rust API below exists so the crate can be tested on its own.
//!
//! Decoded pixels are handed back through caller owned buffers so that the
//! engine keeps control over allocation and row stride.

mod apng_codec;
mod format;
mod gif_codec;
mod ico_codec;
mod jpeg_codec;
mod png_codec;
mod png_encode;
mod webp_codec;

use std::cell::RefCell;
use std::ffi::{c_char, c_int, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};

pub use format::Format;

pub const FORMAT_UNKNOWN: i32 = 0;
pub const FORMAT_PNG: i32 = 1;
pub const FORMAT_JPEG: i32 = 2;
pub const FORMAT_WEBP: i32 = 3;
pub const FORMAT_ICO: i32 = 4;
pub const FORMAT_GIF: i32 = 5;

/// Why an image could not be opened.
#[derive(Debug)]
pub enum OpenError {
  /// The container is not one of ours, or it is one we deliberately decline
  /// (animated PNG, which the engine's `APNGImageGenerator` handles) so that
  /// the registry can fall back to another decoder.
  Unsupported,
  /// The container was recognized but the payload is not decodable.
  Invalid(String),
}

/// Image metadata shared with C++.
#[repr(C)]
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct FlutterImageCodecInfo {
  pub width: u32,
  pub height: u32,
  pub frame_count: u32,
  /// Number of plays, 0 meaning "loop forever".
  pub loop_count: u32,
  pub has_alpha: i32,
  pub format: i32,
}

/// Per frame metadata shared with C++.
#[repr(C)]
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct FlutterImageFrameInfo {
  pub duration_ms: u32,
  pub pos_x: i32,
  pub pos_y: i32,
  pub width: i32,
  pub height: i32,
  pub dispose_to_background: i32,
  pub no_blend: i32,
  pub has_alpha: i32,
}

enum Image {
  Png(png_codec::PngImage),
  Apng(apng_codec::ApngImage),
  Jpeg(jpeg_codec::JpegImage),
  Webp(webp_codec::WebpImage),
  Ico(ico_codec::IcoImage),
  Gif(gif_codec::GifImage),
}

/// A decoder for one encoded image.
pub struct ImageDecoder {
  image: Image,
  info: FlutterImageCodecInfo,
  /// The embedded ICC profile, empty when the image has none. It is exposed to
  /// the engine so wide gamut content keeps its colour space instead of being
  /// assumed to be sRGB.
  icc: Vec<u8>,
}

impl ImageDecoder {
  /// Sniff `data` and build a decoder for it.
  pub fn open(data: &[u8]) -> Result<ImageDecoder, OpenError> {
    let detected = format::detect(data);
    let (image, info, icc) = match detected {
      Format::Png if apng_codec::is_animated(data) => {
        let apng = apng_codec::open(data)?;
        let info = FlutterImageCodecInfo {
          width: apng.width(),
          height: apng.height(),
          frame_count: apng.frame_count(),
          loop_count: apng.loop_count,
          has_alpha: i32::from(apng.has_alpha),
          format: FORMAT_PNG,
        };
        // The synthesized frames carry no profile; an animation is rendered in
        // the display's colour space anyway.
        (Image::Apng(apng), info, Vec::new())
      },
      Format::Png => {
        let png = png_codec::open(data)?;
        let info = FlutterImageCodecInfo {
          width: png.width,
          height: png.height,
          frame_count: 1,
          loop_count: 1,
          has_alpha: i32::from(png.has_alpha),
          format: FORMAT_PNG,
        };
        let icc = png.icc.clone();
        (Image::Png(png), info, icc)
      },
      Format::Jpeg => {
        let jpeg = jpeg_codec::open(data)?;
        let info = FlutterImageCodecInfo {
          width: jpeg.width,
          height: jpeg.height,
          frame_count: 1,
          loop_count: 1,
          // JPEG has no alpha channel.
          has_alpha: 0,
          format: FORMAT_JPEG,
        };
        let icc = jpeg.icc.clone();
        (Image::Jpeg(jpeg), info, icc)
      },
      Format::Webp => {
        let webp = webp_codec::WebpImage::open(data)?;
        let info = FlutterImageCodecInfo {
          width: webp.width,
          height: webp.height,
          frame_count: webp.frame_count,
          loop_count: webp.loop_count,
          has_alpha: i32::from(webp.has_alpha),
          format: FORMAT_WEBP,
        };
        let icc = webp.icc.clone();
        (Image::Webp(webp), info, icc)
      },
      Format::Ico => {
        let ico = ico_codec::open(data)?;
        let info = FlutterImageCodecInfo {
          width: ico.width,
          height: ico.height,
          frame_count: 1,
          loop_count: 1,
          has_alpha: i32::from(ico.has_alpha),
          format: FORMAT_ICO,
        };
        let icc = ico.icc.clone();
        (Image::Ico(ico), info, icc)
      },
      Format::Gif => {
        let gif = gif_codec::open(data)?;
        let info = FlutterImageCodecInfo {
          width: gif.width(),
          height: gif.height(),
          frame_count: gif.frame_count(),
          loop_count: gif.loop_count,
          has_alpha: i32::from(gif.has_alpha),
          format: FORMAT_GIF,
        };
        // GIF carries no colour profile.
        (Image::Gif(gif), info, Vec::new())
      },
      Format::Unknown => return Err(OpenError::Unsupported),
    };
    Ok(ImageDecoder { image, info, icc })
  }

  pub fn info(&self) -> FlutterImageCodecInfo {
    self.info
  }

  /// The embedded ICC profile, empty when there is none.
  pub fn icc_profile(&self) -> &[u8] {
    &self.icc
  }

  pub fn frame_info(&mut self, frame: u32) -> Result<FlutterImageFrameInfo, String> {
    match &mut self.image {
      Image::Png(_) | Image::Jpeg(_) | Image::Ico(_) => {
        if frame != 0 {
          return Err(format!("still image has no frame {frame}"));
        }
        Ok(FlutterImageFrameInfo {
          duration_ms: 0,
          pos_x: 0,
          pos_y: 0,
          width: self.info.width as i32,
          height: self.info.height as i32,
          dispose_to_background: 0,
          no_blend: 1,
          has_alpha: self.info.has_alpha,
        })
      },
      Image::Apng(apng) => {
        let duration_ms = apng.frame_duration_ms(frame).ok_or_else(|| {
          format!("apng has no frame {frame}")
        })?;
        Ok(FlutterImageFrameInfo {
          duration_ms,
          pos_x: 0,
          pos_y: 0,
          width: self.info.width as i32,
          height: self.info.height as i32,
          dispose_to_background: 0,
          no_blend: 1,
          has_alpha: self.info.has_alpha,
        })
      },
      Image::Gif(gif) => {
        let duration_ms = gif.frame_duration_ms(frame).ok_or_else(|| {
          format!("gif has no frame {frame}")
        })?;
        Ok(FlutterImageFrameInfo {
          duration_ms,
          pos_x: 0,
          pos_y: 0,
          width: self.info.width as i32,
          height: self.info.height as i32,
          // Frames arrive composited, so the engine must neither clear the
          // canvas after displaying one nor blend the next one over it.
          dispose_to_background: 0,
          no_blend: 1,
          has_alpha: self.info.has_alpha,
        })
      },
      Image::Webp(webp) => {
        let frame_info = webp.frame_info(frame)?;
        Ok(FlutterImageFrameInfo {
          duration_ms: frame_info.duration_ms,
          pos_x: 0,
          pos_y: 0,
          width: frame_info.width as i32,
          height: frame_info.height as i32,
          // Frames arrive composited, so the engine must neither clear the
          // canvas after displaying one nor blend the next one over it.
          dispose_to_background: 0,
          no_blend: 1,
          has_alpha: i32::from(frame_info.has_alpha),
        })
      },
    }
  }

  /// Decode `frame` into `dst` as tightly packed RGBA rows of `row_bytes`
  /// bytes each.
  pub fn decode(&mut self, frame: u32, dst: &mut [u8], row_bytes: usize) -> Result<(), String> {
    match &mut self.image {
      Image::Png(png) => {
        if frame != 0 {
          return Err(format!("still image has no frame {frame}"));
        }
        copy_rows(&png.rgba, png.width, png.height, dst, row_bytes)
      },
      Image::Jpeg(jpeg) => {
        if frame != 0 {
          return Err(format!("still image has no frame {frame}"));
        }
        copy_rows(&jpeg.rgba, jpeg.width, jpeg.height, dst, row_bytes)
      },
      Image::Webp(webp) => webp.decode_frame(frame, dst, row_bytes),
      Image::Apng(apng) => apng.decode_frame(frame, dst, row_bytes),
      Image::Gif(gif) => gif.decode_frame(frame, dst, row_bytes),
      Image::Ico(ico) => {
        if frame != 0 {
          return Err(format!("still image has no frame {frame}"));
        }
        copy_rows(&ico.rgba, ico.width, ico.height, dst, row_bytes)
      },
    }
  }
}

fn copy_rows(
  rgba: &[u8],
  width: u32,
  height: u32,
  dst: &mut [u8],
  row_bytes: usize,
) -> Result<(), String> {
  let src_stride = width as usize * 4;
  if row_bytes < src_stride {
    return Err(format!("row stride {row_bytes} < {src_stride}"));
  }
  if width == 0 || height == 0 {
    return Err("zero sized image".to_string());
  }
  let required = (height as usize - 1) * row_bytes + src_stride;
  if dst.len() < required {
    return Err(format!("destination holds {} bytes, needed {required}", dst.len()));
  }
  for y in 0..height as usize {
    dst[y * row_bytes..y * row_bytes + src_stride]
      .copy_from_slice(&rgba[y * src_stride..(y + 1) * src_stride]);
  }
  Ok(())
}

thread_local! {
  /// The message describing the most recent failure on this thread.
  static LAST_ERROR: RefCell<CString> = RefCell::new(CString::new("").unwrap_or_default());
}

fn set_last_error(message: &str) {
  // Interior NUL bytes would truncate the string; replace them so the message
  // stays readable.
  let sanitized = message.replace('\0', " ");
  LAST_ERROR.with(|slot| {
    *slot.borrow_mut() = CString::new(sanitized).unwrap_or_default();
  });
}

/// The message describing the most recent failure on the calling thread.
///
/// The pointer stays valid until the next call on the same thread.
#[no_mangle]
pub extern "C" fn flutter_image_codec_last_error() -> *const c_char {
  LAST_ERROR.with(|slot| slot.borrow().as_ptr())
}

/// Sniff the container of an encoded image.
///
/// # Safety
///
/// `data` must point to at least `len` readable bytes, or be null with `len`
/// zero.
#[no_mangle]
pub unsafe extern "C" fn flutter_image_codec_detect(data: *const u8, len: usize) -> c_int {
  if data.is_null() || len == 0 {
    return FORMAT_UNKNOWN;
  }
  // SAFETY: the caller guarantees `len` readable bytes at `data`.
  let bytes = unsafe { std::slice::from_raw_parts(data, len) };
  format::detect(bytes).as_c_int()
}

/// Open an encoded image.
///
/// Returns null when the image is not supported or not decodable; see
/// [`flutter_image_codec_last_error`]. An empty message means the input is
/// simply not one of the containers this crate handles, so the caller should
/// fall back to another decoder.
///
/// # Safety
///
/// `data` must point to at least `len` readable bytes, and `out_info` must be
/// either null or a valid, writable `FlutterImageCodecInfo`.
#[no_mangle]
pub unsafe extern "C" fn flutter_image_decoder_create(
  data: *const u8,
  len: usize,
  out_info: *mut FlutterImageCodecInfo,
) -> *mut ImageDecoder {
  let result = catch_unwind(AssertUnwindSafe(|| {
    if data.is_null() || len == 0 {
      return Err(OpenError::Unsupported);
    }
    // SAFETY: the caller guarantees `len` readable bytes at `data`.
    let bytes = unsafe { std::slice::from_raw_parts(data, len) };
    ImageDecoder::open(bytes)
  }));

  match result {
    Ok(Ok(decoder)) => {
      set_last_error("");
      if !out_info.is_null() {
        // SAFETY: the caller guarantees `out_info` is writable.
        unsafe { *out_info = decoder.info };
      }
      Box::into_raw(Box::new(decoder))
    },
    Ok(Err(OpenError::Unsupported)) => {
      set_last_error("");
      std::ptr::null_mut()
    },
    Ok(Err(OpenError::Invalid(message))) => {
      set_last_error(&message);
      std::ptr::null_mut()
    },
    Err(_) => {
      set_last_error("image decoder panicked");
      std::ptr::null_mut()
    },
  }
}

/// Release a decoder returned by [`flutter_image_decoder_create`].
///
/// # Safety
///
/// `decoder` must be null or a pointer returned by
/// [`flutter_image_decoder_create`] that has not been destroyed yet.
#[no_mangle]
pub unsafe extern "C" fn flutter_image_decoder_destroy(decoder: *mut ImageDecoder) {
  if decoder.is_null() {
    return;
  }
  // SAFETY: the pointer came from `Box::into_raw` above and is released once.
  drop(unsafe { Box::from_raw(decoder) });
}

/// Read the display metadata of `frame`.
///
/// Returns 0 on success and -1 on failure.
///
/// # Safety
///
/// `decoder` must be a live decoder and `out_frame_info` must be either null or
/// writable.
#[no_mangle]
pub unsafe extern "C" fn flutter_image_decoder_frame_info(
  decoder: *mut ImageDecoder,
  frame: u32,
  out_frame_info: *mut FlutterImageFrameInfo,
) -> c_int {
  if decoder.is_null() {
    set_last_error("null decoder");
    return -1;
  }
  // SAFETY: the caller guarantees a live decoder.
  let decoder = unsafe { &mut *decoder };
  match catch_unwind(AssertUnwindSafe(|| decoder.frame_info(frame))) {
    Ok(Ok(info)) => {
      set_last_error("");
      if !out_frame_info.is_null() {
        // SAFETY: the caller guarantees the out pointer is writable.
        unsafe { *out_frame_info = info };
      }
      0
    },
    Ok(Err(message)) => {
      set_last_error(&message);
      -1
    },
    Err(_) => {
      set_last_error("image decoder panicked");
      -1
    },
  }
}

/// The embedded ICC profile.
///
/// Returns a pointer to the profile bytes owned by the decoder, valid until the
/// decoder is destroyed, and sets `out_len`. Returns null and sets `out_len` to
/// zero when the image carries no profile.
///
/// # Safety
///
/// `decoder` must be a live decoder and `out_len` must be null or writable.
#[no_mangle]
pub unsafe extern "C" fn flutter_image_decoder_icc_profile(
  decoder: *mut ImageDecoder,
  out_len: *mut usize,
) -> *const u8 {
  if decoder.is_null() {
    if !out_len.is_null() {
      // SAFETY: the caller guarantees the out pointer is writable.
      unsafe { *out_len = 0 };
    }
    return std::ptr::null();
  }
  // SAFETY: the caller guarantees a live decoder.
  let decoder = unsafe { &*decoder };
  let icc = decoder.icc_profile();
  if !out_len.is_null() {
    // SAFETY: the caller guarantees the out pointer is writable.
    unsafe { *out_len = icc.len() };
  }
  if icc.is_empty() {
    return std::ptr::null();
  }
  icc.as_ptr()
}

/// Encode 8-bit, unpremultiplied RGBA pixels as a PNG.
///
/// Returns a buffer of `*out_len` bytes that the caller must release with
/// [`flutter_image_codec_free_buffer`], or null on failure (see
/// [`flutter_image_codec_last_error`]).
///
/// # Safety
///
/// `pixels` must point to at least `(height - 1) * row_bytes + width * 4`
/// readable bytes, and `out_len` must be null or writable.
#[no_mangle]
pub unsafe extern "C" fn flutter_image_codec_encode_png(
  pixels: *const u8,
  width: u32,
  height: u32,
  row_bytes: usize,
  out_len: *mut usize,
) -> *mut u8 {
  if !out_len.is_null() {
    // SAFETY: the caller guarantees the out pointer is writable.
    unsafe { *out_len = 0 };
  }
  if pixels.is_null() || width == 0 || height == 0 {
    set_last_error("png: nothing to encode");
    return std::ptr::null_mut();
  }

  let result = catch_unwind(AssertUnwindSafe(|| {
    let src_stride = width as usize * 4;
    if row_bytes < src_stride {
      return Err(format!("png: row stride {row_bytes} < {src_stride}"));
    }
    let len = (height as usize - 1) * row_bytes + src_stride;
    // SAFETY: the caller guarantees `len` readable bytes at `pixels`.
    let rgba = unsafe { std::slice::from_raw_parts(pixels, len) };
    png_encode::encode(width, height, rgba, row_bytes)
  }));

  match result {
    Ok(Ok(bytes)) => {
      set_last_error("");
      let mut boxed = bytes.into_boxed_slice();
      let length = boxed.len();
      let pointer = boxed.as_mut_ptr();
      std::mem::forget(boxed);
      if !out_len.is_null() {
        // SAFETY: the caller guarantees the out pointer is writable.
        unsafe { *out_len = length };
      }
      pointer
    },
    Ok(Err(message)) => {
      set_last_error(&message);
      std::ptr::null_mut()
    },
    Err(_) => {
      set_last_error("png: encoder panicked");
      std::ptr::null_mut()
    },
  }
}

/// Release a buffer returned by [`flutter_image_codec_encode_png`].
///
/// # Safety
///
/// `data` and `len` must be exactly what that function returned, and the buffer
/// must not be used afterwards.
#[no_mangle]
pub unsafe extern "C" fn flutter_image_codec_free_buffer(data: *mut u8, len: usize) {
  if data.is_null() || len == 0 {
    return;
  }
  // SAFETY: the buffer was allocated as a `Box<[u8]>` of exactly `len` bytes.
  drop(unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(data, len)) });
}

/// Decode `frame` into `dst` as tightly packed RGBA.
///
/// Returns 0 on success and -1 on failure.
///
/// # Safety
///
/// `decoder` must be a live decoder and `dst` must point to `dst_len` writable
/// bytes.
#[no_mangle]
pub unsafe extern "C" fn flutter_image_decoder_decode(
  decoder: *mut ImageDecoder,
  frame: u32,
  dst: *mut u8,
  dst_len: usize,
  row_bytes: usize,
) -> c_int {
  if decoder.is_null() || dst.is_null() || dst_len == 0 {
    set_last_error("null decoder or destination");
    return -1;
  }
  // SAFETY: the caller guarantees a live decoder.
  let decoder = unsafe { &mut *decoder };
  // SAFETY: the caller guarantees `dst_len` writable bytes at `dst`.
  let buffer = unsafe { std::slice::from_raw_parts_mut(dst, dst_len) };
  match catch_unwind(AssertUnwindSafe(|| decoder.decode(frame, buffer, row_bytes))) {
    Ok(Ok(())) => {
      set_last_error("");
      0
    },
    Ok(Err(message)) => {
      set_last_error(&message);
      -1
    },
    Err(_) => {
      set_last_error("image decoder panicked");
      -1
    },
  }
}

/// Convenience wrapper used by the crate's tests: decode a still image to
/// densely packed RGBA.
pub fn decode_rgba(data: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
  let mut decoder = match ImageDecoder::open(data) {
    Ok(decoder) => decoder,
    Err(OpenError::Unsupported) => return Err("unsupported".to_string()),
    Err(OpenError::Invalid(message)) => return Err(message),
  };
  let info = decoder.info();
  let row_bytes = info.width as usize * 4;
  let mut rgba = vec![0u8; row_bytes * info.height as usize];
  decoder.decode(0, &mut rgba, row_bytes)?;
  Ok((info.width, info.height, rgba))
}
