// Copyright 2013 The Flutter Authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

#include "flutter/lib/ui/painting/image_generator_rust.h"

#include <cstring>
#include <utility>

#include "flutter/fml/logging.h"
#include "third_party/skia/include/codec/SkCodecAnimation.h"
#include "third_party/skia/include/core/SkAlphaType.h"
#include "third_party/skia/include/core/SkColorSpace.h"
#include "third_party/skia/include/core/SkColorType.h"
#include "third_party/skia/include/core/SkPixmap.h"
#include "third_party/skia/include/core/SkSamplingOptions.h"

namespace flutter {

namespace {

void LogDecoderError(const char* context) {
  const char* message = flutter_image_codec_last_error();
  if (message == nullptr || message[0] == '\0') {
    FML_LOG(ERROR) << context << ": unknown failure";
    return;
  }
  FML_LOG(ERROR) << context << ": " << message;
}

}  // namespace

RustImageGenerator::RustImageGenerator(const sk_sp<SkData>& buffer,
                                       FlutterImageDecoder* decoder,
                                       const FlutterImageCodecInfo& codec_info)
    : buffer_(buffer),
      decoder_(decoder),
      frame_count_(codec_info.frame_count == 0 ? 1 : codec_info.frame_count),
      play_count_(codec_info.loop_count == 0 ? kInfinitePlayCount
                                             : codec_info.loop_count) {
  // Carry the encoded colour space over to Skia. Impeller reads it back out of
  // this `SkImageInfo` to decide between SDR, extended range and HDR uploads,
  // so dropping it here would silently flatten wide gamut images.
  sk_sp<SkColorSpace> color_space;
  size_t icc_length = 0;
  const uint8_t* icc =
      flutter_image_decoder_icc_profile(decoder_, &icc_length);
  if (icc != nullptr && icc_length > 0) {
    color_space = SkColorSpace::MakeICC(icc, icc_length);
    if (!color_space) {
      FML_DLOG(WARNING) << "Unsupported ICC profile in image; "
                           "assuming sRGB.";
    }
  }

  info_ = SkImageInfo::Make(static_cast<int32_t>(codec_info.width),
                            static_cast<int32_t>(codec_info.height),
                            kRGBA_8888_SkColorType, kPremul_SkAlphaType,
                            std::move(color_space));
}

RustImageGenerator::~RustImageGenerator() {
  if (decoder_ != nullptr) {
    flutter_image_decoder_destroy(decoder_);
    decoder_ = nullptr;
  }
}

std::unique_ptr<ImageGenerator> RustImageGenerator::MakeFromData(
    const sk_sp<SkData>& buffer) {
  if (!buffer || buffer->size() == 0) {
    return nullptr;
  }

  FlutterImageCodecInfo codec_info = {};
  const auto* bytes = reinterpret_cast<const uint8_t*>(buffer->data());
  FlutterImageDecoder* decoder =
      flutter_image_decoder_create(bytes, buffer->size(), &codec_info);
  if (decoder == nullptr) {
    // An empty message means the container is simply not one of ours, e.g. a
    // GIF or an animated PNG, and the remaining factories should handle it.
    const char* message = flutter_image_codec_last_error();
    if (message != nullptr && message[0] != '\0') {
      LogDecoderError("Rust image decoder could not open image");
    }
    return nullptr;
  }

  if (codec_info.width == 0 || codec_info.height == 0) {
    FML_LOG(ERROR) << "Rust image decoder reported an empty image.";
    flutter_image_decoder_destroy(decoder);
    return nullptr;
  }

  return std::unique_ptr<ImageGenerator>(
      new RustImageGenerator(buffer, decoder, codec_info));
}

const SkImageInfo& RustImageGenerator::GetInfo() {
  return info_;
}

unsigned int RustImageGenerator::GetFrameCount() const {
  return frame_count_;
}

unsigned int RustImageGenerator::GetPlayCount() const {
  return frame_count_ > 1 ? play_count_ : 1;
}

const ImageGenerator::FrameInfo RustImageGenerator::GetFrameInfo(
    unsigned int frame_index) {
  FlutterImageFrameInfo frame_info = {};
  if (flutter_image_decoder_frame_info(decoder_, frame_index, &frame_info) !=
      0) {
    LogDecoderError("Rust image decoder could not describe frame");
    return {};
  }

  FrameInfo info;
  // Frames are handed out fully composited, so no frame ever depends on an
  // earlier one and the decoder itself has already blended them.
  info.required_frame = std::nullopt;
  info.duration = frame_info.duration_ms;
  info.disposal_method = SkCodecAnimation::DisposalMethod::kKeep;
  info.disposal_rect = std::nullopt;
  info.blend_mode = SkCodecAnimation::Blend::kSrc;
  return info;
}

SkISize RustImageGenerator::GetScaledDimensions(float desired_scale) {
  // The Rust decoders do not do sub-pixel decoding, so the caller resizes the
  // decoded image instead (see `ImageFromCompressedData`).
  return info_.dimensions();
}

bool RustImageGenerator::GetPixels(const SkImageInfo& info,
                                   void* pixels,
                                   size_t row_bytes,
                                   unsigned int frame_index,
                                   std::optional<unsigned int> prior_frame) {
  if (decoder_ == nullptr || pixels == nullptr) {
    return false;
  }
  if (frame_index >= frame_count_) {
    return false;
  }
  // Composited frames do not make use of the caller's backdrop hint.
  static_cast<void>(prior_frame);

  const size_t width = static_cast<size_t>(info_.width());
  const size_t height = static_cast<size_t>(info_.height());
  const size_t decoded_row_bytes = width * 4;

  pixels_.resize(decoded_row_bytes * height);
  if (flutter_image_decoder_decode(decoder_, frame_index, pixels_.data(),
                                   pixels_.size(), decoded_row_bytes) != 0) {
    LogDecoderError("Rust image decoder could not decode frame");
    return false;
  }

  // Decoded pixels are unpremultiplied RGBA; `readPixels`/`scalePixels` apply
  // the colour type and alpha type conversion the caller asked for.
  const SkImageInfo decoded_info = SkImageInfo::Make(
      info_.width(), info_.height(), kRGBA_8888_SkColorType, kUnpremul_SkAlphaType);
  SkPixmap src(decoded_info, pixels_.data(), decoded_row_bytes);
  SkPixmap dst(info, pixels, row_bytes);

  if (src.dimensions() == dst.dimensions()) {
    return src.readPixels(dst);
  }
  return src.scalePixels(dst,
                         SkSamplingOptions(SkFilterMode::kLinear,
                                           SkMipmapMode::kNone));
}

}  // namespace flutter
