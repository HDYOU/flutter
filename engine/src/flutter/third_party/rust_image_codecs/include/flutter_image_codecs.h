// Copyright 2013 The Flutter Authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

#ifndef FLUTTER_THIRD_PARTY_RUST_IMAGE_CODECS_INCLUDE_FLUTTER_IMAGE_CODECS_H_
#define FLUTTER_THIRD_PARTY_RUST_IMAGE_CODECS_INCLUDE_FLUTTER_IMAGE_CODECS_H_

// C ABI of `//flutter/third_party/rust_image_codecs`, the memory safe
// replacement for the libwebp, libjpeg-turbo, libpng and wuffs decoders the
// engine used to link. Pixels are always 8-bit RGBA, unpremultiplied, tightly packed
// per row (the caller chooses the row stride).
//
// Every entry point is panic free from the caller's point of view: a Rust
// panic is caught and reported as a failure with a message available from
// `flutter_image_codec_last_error`.

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef enum {
  kFlutterImageFormatUnknown = 0,
  kFlutterImageFormatPng = 1,
  kFlutterImageFormatJpeg = 2,
  kFlutterImageFormatWebp = 3,
  kFlutterImageFormatIco = 4,
  kFlutterImageFormatGif = 5,
} FlutterImageFormat;

typedef struct {
  uint32_t width;
  uint32_t height;
  uint32_t frame_count;
  // Number of plays, 0 meaning "loop forever".
  uint32_t loop_count;
  int32_t has_alpha;
  int32_t format;
} FlutterImageCodecInfo;

typedef struct {
  uint32_t duration_ms;
  int32_t pos_x;
  int32_t pos_y;
  int32_t width;
  int32_t height;
  int32_t dispose_to_background;
  int32_t no_blend;
  int32_t has_alpha;
} FlutterImageFrameInfo;

// Opaque decoder handle.
typedef struct FlutterImageDecoder FlutterImageDecoder;

// Sniff the container of an encoded image. Returns a `FlutterImageFormat`.
int32_t flutter_image_codec_detect(const uint8_t* data, size_t len);

// Opens `data`. Returns NULL when the image is unsupported or undecodable.
// An empty `flutter_image_codec_last_error()` after a NULL result means the
// input is simply not a container this library handles (for example an
// animated PNG, or a GIF), and the caller should fall back to another decoder.
// `out_info` may be NULL.
FlutterImageDecoder* flutter_image_decoder_create(const uint8_t* data,
                                                  size_t len,
                                                  FlutterImageCodecInfo* out_info);

// Releases a decoder. Passing NULL is a no-op.
void flutter_image_decoder_destroy(FlutterImageDecoder* decoder);

// Reads the display metadata of `frame`. Returns 0 on success, -1 on failure.
int32_t flutter_image_decoder_frame_info(FlutterImageDecoder* decoder,
                                         uint32_t frame,
                                         FlutterImageFrameInfo* out_frame_info);

// The embedded ICC profile, or NULL when the image has none. The bytes belong
// to the decoder and stay valid until it is destroyed. `out_len` receives the
// profile size and is set to zero when there is no profile. Used to tag wide
// gamut content so Impeller can render it without flattening it to sRGB.
const uint8_t* flutter_image_decoder_icc_profile(FlutterImageDecoder* decoder,
                                                 size_t* out_len);

// Decodes `frame` into `dst` as RGBA rows of `row_bytes` bytes each.
// Returns 0 on success, -1 on failure.
int32_t flutter_image_decoder_decode(FlutterImageDecoder* decoder,
                                     uint32_t frame,
                                     uint8_t* dst,
                                     size_t dst_len,
                                     size_t row_bytes);

// Encodes `width` x `height` 8-bit, unpremultiplied RGBA pixels as a PNG.
// `row_bytes` must be at least `width * 4`; extra bytes per row are padding and
// are dropped. Returns a buffer of `*out_len` bytes that must be released with
// `flutter_image_codec_free_buffer`, or NULL on failure.
uint8_t* flutter_image_codec_encode_png(const uint8_t* pixels,
                                        uint32_t width,
                                        uint32_t height,
                                        size_t row_bytes,
                                        size_t* out_len);

// Releases a buffer returned by `flutter_image_codec_encode_png`.
void flutter_image_codec_free_buffer(uint8_t* data, size_t len);

// A message describing the most recent failure on the calling thread. The
// pointer stays valid until the next call on that thread. Never NULL.
const char* flutter_image_codec_last_error(void);

#ifdef __cplusplus
}  // extern "C"
#endif

#endif  // FLUTTER_THIRD_PARTY_RUST_IMAGE_CODECS_INCLUDE_FLUTTER_IMAGE_CODECS_H_
