// Copyright 2013 The Flutter Authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

#include "flutter/lib/ui/painting/image_png_encoder.h"

#include <cstdint>
#include <vector>

#include "flutter/fml/logging.h"
#include "third_party/skia/include/core/SkAlphaType.h"
#include "third_party/skia/include/core/SkColorType.h"
#include "third_party/skia/include/core/SkImageInfo.h"

#if defined(FLUTTER_USE_RUST_IMAGE_CODECS)
#include "flutter_image_codecs.h"
#else
#include "third_party/skia/include/encode/SkPngEncoder.h"
#endif

namespace flutter {

sk_sp<SkData> EncodeImageToPng(const sk_sp<SkImage>& image) {
  if (!image) {
    return nullptr;
  }

#if !defined(FLUTTER_USE_RUST_IMAGE_CODECS)
  // Web builds do not compile the Rust library and still have libpng from Skia.
  return SkPngEncoder::Encode(nullptr, image.get(), SkPngEncoder::Options{});
#else

  const SkImageInfo info =
      SkImageInfo::Make(image->width(), image->height(), kRGBA_8888_SkColorType,
                        kUnpremul_SkAlphaType, image->refColorSpace());
  const size_t row_bytes = info.minRowBytes();
  if (row_bytes == 0) {
    return nullptr;
  }

  const size_t height = static_cast<size_t>(info.height());
  const size_t byte_count = row_bytes * height;
  // A width or height this large would overflow the size computation above.
  if (byte_count / row_bytes != height) {
    return nullptr;
  }

  std::vector<uint8_t> pixels(byte_count);
  if (!image->readPixels(info, pixels.data(), row_bytes, 0, 0)) {
    return nullptr;
  }

  size_t png_length = 0;
  uint8_t* png = flutter_image_codec_encode_png(
      pixels.data(), static_cast<uint32_t>(info.width()),
      static_cast<uint32_t>(info.height()), row_bytes, &png_length);
  if (png == nullptr) {
    FML_LOG(ERROR) << "PNG encoding failed: " << flutter_image_codec_last_error();
    return nullptr;
  }

  auto data = SkData::MakeWithCopy(png, png_length);
  flutter_image_codec_free_buffer(png, png_length);
  return data;
#endif  // defined(FLUTTER_USE_RUST_IMAGE_CODECS)
}

}  // namespace flutter
