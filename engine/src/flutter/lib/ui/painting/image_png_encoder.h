// Copyright 2013 The Flutter Authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

#ifndef FLUTTER_LIB_UI_PAINTING_IMAGE_PNG_ENCODER_H_
#define FLUTTER_LIB_UI_PAINTING_IMAGE_PNG_ENCODER_H_

#include "third_party/skia/include/core/SkData.h"
#include "third_party/skia/include/core/SkImage.h"

namespace flutter {

/// @brief  Encodes `image` as a PNG with the Rust encoder in
///         `//flutter/third_party/rust_image_codecs`, which takes the place of
///         `SkPngEncoder` and the bundled libpng behind it.
///
///         This is what `Image.toByteData(format: png)` and the rasterizer's
///         picture serialisation use, so the engine no longer links libpng at
///         all. Pixels are read back as unpremultiplied 8-bit RGBA and encoded
///         with an RGBA colour type, matching what the Skia encoder produced.
///
/// @return the encoded bytes, or null when the image cannot be read back or the
///         encoder fails.
sk_sp<SkData> EncodeImageToPng(const sk_sp<SkImage>& image);

}  // namespace flutter

#endif  // FLUTTER_LIB_UI_PAINTING_IMAGE_PNG_ENCODER_H_
