# rust_image_codecs

Memory safe replacements for the C image decoders the Flutter engine used to
link, wired into the engine through `flutter::RustImageGenerator`:

| Container | Bundled C library                     | Rust replacement                        |
| --------- | ------------------------------------- | --------------------------------------- |
| WebP      | libwebp (`//flutter/third_party/libwebp`)        | [`wpd`](https://github.com/halidecx/wpd) |
| JPEG      | libjpeg-turbo (`//flutter/third_party/libjpeg-turbo`) | `libjpeg-turbo-rs`                |
| PNG       | libpng (`//flutter/third_party/libpng`)          | `image-png` (crate `png`)                |

## What it does

`include/flutter_image_codecs.h` is a small C ABI. A decoder opened from an
encoded buffer is asked for metadata (`flutter_image_decoder_frame_info`) and
then for pixels (`flutter_image_decoder_decode`), which are written as 8-bit,
unpremultiplied RGBA into a caller owned buffer with a caller chosen row
stride. No allocation happens across the boundary, so the engine keeps its own
accounting of image memory.

Behaviour worth knowing:

* PNG: single frame images only. Animated PNGs are declined (the create call
  returns `NULL` with an empty error message) so that the engine's existing
  `flutter::APNGImageGenerator`, which owns the APNG disposal and blending
  logic, keeps handling them.
* PNG: 16-bit images are declined for the same reason. Skia hands them to the
  engine as `F16` so extended range content is not clipped; decoding them to
  eight bits per channel here would silently narrow them.
* Colour profiles: an embedded ICC profile is passed through to the caller
  (`flutter_image_decoder_icc_profile`) and attached to the decoded image's
  `SkImageInfo` by `flutter::RustImageGenerator`. Impeller reads that colour
  space to decide between SDR, extended range and HDR uploads, so without it
  Display P3 and other wide gamut images would be treated as sRGB.
* JPEG: decoded straight to RGBA, so grayscale, CMYK and YCCK inputs all take
  the same path.
* WebP: frames are handed out **composited**, meaning every frame is the full
  canvas with the frame already blended in. The frame info therefore reports a
  full canvas rectangle that replaces its predecessor, and
  `flutter::MultiFrameCodec` only has to copy pixels.
* Every entry point catches Rust panics and reports them as a failure, so a
  malformed image can never unwind into the C++ caller.

## Using the engine-side generator

`FLUTTER_USE_RUST_IMAGE_CODECS` (defined by the GN config in `BUILD.gn`) turns
the integration on. `flutter::ImageGeneratorRegistry` then installs
`flutter::RustImageGenerator` above the Skia codecs; anything this library
declines falls through to the previous decoder path, so GIF, BMP, WBMP, ICO,
APNG and platform decoders are unaffected.

## Both rendering backends

The engine decodes compressed images through `flutter::ImageDescriptor`, which
asks `ImageGeneratorRegistry` for a generator and then calls `GetInfo`,
`GetFrameInfo` and `GetPixels`. Both `flutter::ImageDecoderSkia` and
`flutter::ImageDecoderImpeller` go through that same descriptor, and Impeller's
`DecodeToBitmap` reads pixels from the descriptor's `SkPixmap` rather than
invoking an `SkCodec` itself. Registering `flutter::RustImageGenerator` above
the Skia codecs therefore covers the Impeller backend as well as the Skia one;
the only `SkCodec` use left in `impeller/` is its playground test harness.

## Building stand alone

```sh
cargo build --release
cargo test --release
```

The engine build invokes `cargo` through `build_rust_library.py`, which maps a
GN target to a Rust target triple and copies the resulting `staticlib` into
`$target_out_dir`.

## Dependencies and offline builds

`wpd` is consumed from git at a pinned revision because it is not published on
crates.io; `libjpeg-turbo-rs` and `png` come from crates.io.

The engine builds with network access disabled, so a release checkout vendors
the dependency sources:

```sh
cargo vendor --versioned-dirs third_party/vendor > .cargo/config.toml
```

`build_rust_library.py` passes `--offline` when `third_party/vendor` exists, and
`Cargo.lock` is checked in so the pinned versions are reproducible either way.

## Licenses

* `wpd`: BSD-2-Clause.
* `libjpeg-turbo-rs`: see the crate's license file (libjpeg-turbo compatible).
* `image-png`: MIT OR Apache-2.0.

These are compatible with Flutter's BSD-3-Clause licensing; the engine's
`LICENSES`/`NOTICES` generation picks the crate licenses up through the normal
`third_party` machinery.
