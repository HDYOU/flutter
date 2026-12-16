// Copyright 2013 The Flutter Authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

#ifndef FLUTTER_LIB_UI_PAINTING_IMAGE_GENERATOR_RUST_H_
#define FLUTTER_LIB_UI_PAINTING_IMAGE_GENERATOR_RUST_H_

#include <cstdint>
#include <memory>
#include <optional>
#include <vector>

#include "flutter/fml/macros.h"
#include "flutter/lib/ui/painting/image_generator.h"
#include "flutter_image_codecs.h"
#include "third_party/skia/include/core/SkData.h"
#include "third_party/skia/include/core/SkImageInfo.h"

namespace flutter {

/// @brief  Decodes WebP, JPEG, PNG, GIF and ICO with the Rust decoders in
///         `//flutter/third_party/rust_image_codecs` instead of the bundled
///         libwebp, libjpeg-turbo, libpng and wuffs.
///
///         ICO is handled here too, because Skia's ICO codec is built on libpng
///         and the engine no longer links it. Anything else those decoders
///         decline (BMP, WBMP, animated PNG, ...) makes `MakeFromData`
///         return null, which lets `ImageGeneratorRegistry` fall back to the
///         APNG generator, the Skia codecs or a platform decoder.
///
///         Decoding produces unpremultiplied RGBA, which is converted to the
///         alpha type and colour type the caller asked for.
class RustImageGenerator final : public ImageGenerator {
 public:
  /// @brief  Builds a generator if `buffer` holds a WebP, JPEG, PNG, GIF or
  ///         ICO image that the Rust decoders can handle.
  /// @return A generator, or null to let another decoder try.
  static std::unique_ptr<ImageGenerator> MakeFromData(
      const sk_sp<SkData>& buffer);

  ~RustImageGenerator() override;

  // |ImageGenerator|
  const SkImageInfo& GetInfo() override;

  // |ImageGenerator|
  unsigned int GetFrameCount() const override;

  // |ImageGenerator|
  unsigned int GetPlayCount() const override;

  // |ImageGenerator|
  const ImageGenerator::FrameInfo GetFrameInfo(
      unsigned int frame_index) override;

  // |ImageGenerator|
  SkISize GetScaledDimensions(float desired_scale) override;

  // |ImageGenerator|
  bool GetPixels(const SkImageInfo& info,
                 void* pixels,
                 size_t row_bytes,
                 unsigned int frame_index,
                 std::optional<unsigned int> prior_frame) override;

 private:
  RustImageGenerator(const sk_sp<SkData>& buffer,
                     FlutterImageDecoder* decoder,
                     const FlutterImageCodecInfo& codec_info);

  // Encoded bytes, kept alive for the lifetime of the generator even though
  // the Rust decoders copy what they need.
  sk_sp<SkData> buffer_;
  FlutterImageDecoder* decoder_;
  SkImageInfo info_;
  unsigned int frame_count_;
  unsigned int play_count_;
  // Tightly packed unpremultiplied RGBA, reused between frames.
  std::vector<uint8_t> pixels_;

  FML_DISALLOW_COPY_ASSIGN_AND_MOVE(RustImageGenerator);
};

}  // namespace flutter

#endif  // FLUTTER_LIB_UI_PAINTING_IMAGE_GENERATOR_RUST_H_
