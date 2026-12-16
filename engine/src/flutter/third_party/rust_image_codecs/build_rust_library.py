#!/usr/bin/env python3
# Copyright 2013 The Flutter Authors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.

"""Builds the rust_image_codecs static library for a GN toolchain.

GN actions cannot express "run cargo", so this script maps the GN toolchain to
a Rust target triple, runs `cargo build` into a target directory that lives in
the GN output tree, and copies the resulting static library to the file the GN
target declares as its output.
"""

import argparse
import os
import shutil
import subprocess
import sys

CRATE_NAME = "flutter_image_codecs"

# The library file cargo produces, per host platform.
def _library_name(host_is_windows):
    if host_is_windows:
        return CRATE_NAME + ".lib"
    return "lib" + CRATE_NAME + ".a"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--crate-dir", required=True,
                        help="Directory holding Cargo.toml.")
    parser.add_argument("--out-dir", required=True,
                        help="GN target output directory for the static library.")
    parser.add_argument("--target", required=True,
                        help="Rust target triple, e.g. aarch64-linux-android.")
    parser.add_argument("--profile", default="release", choices=["release", "debug"],
                        help="Cargo profile to build.")
    parser.add_argument("--linker", default="",
                        help="Linker to use for cross compilation (optional).")
    parser.add_argument("--ar", default="",
                        help="Archiver to use for cross compilation (optional).")
    parser.add_argument("--rustflag", action="append", default=[],
                        help="Extra rustc flag; may be repeated.")
    parser.add_argument("--offline", action="store_true",
                        help="Forbid network access; requires vendored sources.")
    args = parser.parse_args()

    crate_dir = os.path.abspath(args.crate_dir)
    out_dir = os.path.abspath(args.out_dir)
    target_dir = os.path.join(out_dir, "__cargo")
    os.makedirs(out_dir, exist_ok=True)

    if not os.path.isfile(os.path.join(crate_dir, "Cargo.toml")):
        sys.stderr.write("error: no Cargo.toml in %s\n" % crate_dir)
        return 1

    command = [
        "cargo",
        "build",
        "--manifest-path",
        os.path.join(crate_dir, "Cargo.toml"),
        "--target",
        args.target,
        "--target-dir",
        target_dir,
    ]
    if args.profile == "release":
        command.append("--release")

    vendored = os.path.isdir(os.path.join(crate_dir, "third_party", "vendor"))
    if args.offline or vendored:
        command.append("--offline")

    env = dict(os.environ)
    # Keys are the target triple uppercased, with '-' and '.' replaced by '_'.
    key = args.target.upper().replace("-", "_").replace(".", "_")
    if args.linker:
        env["CARGO_TARGET_%s_LINKER" % key] = args.linker
    if args.ar:
        env["CARGO_TARGET_%s_AR" % key] = args.ar
        env["AR_%s" % args.target] = args.ar
    if args.rustflag:
        existing = env.get("RUSTFLAGS", "")
        env["RUSTFLAGS"] = " ".join([existing] + list(args.rustflag)).strip()

    try:
        subprocess.run(command, check=True, env=env, cwd=crate_dir)
    except FileNotFoundError:
        sys.stderr.write(
            "error: cargo was not found on PATH. The Rust toolchain ("
            "https://rustup.rs, 1.89 or newer) is required to build the "
            "Rust image codecs; pass flutter_use_rust_image_codecs=false to "
            "build with the bundled C decoders instead.\n")
        return 1
    except subprocess.CalledProcessError as error:
        sys.stderr.write("error: cargo build failed with %d\n" % error.returncode)
        return error.returncode

    profile_dir = "debug" if args.profile == "debug" else "release"
    built = os.path.join(target_dir, args.target, profile_dir,
                         _library_name(sys.platform.startswith("win")))
    if not os.path.isfile(built):
        sys.stderr.write("error: expected static library at %s\n" % built)
        return 1

    output = os.path.join(out_dir,
                          _library_name(sys.platform.startswith("win")))
    if os.path.abspath(built) != os.path.abspath(output):
        shutil.copyfile(built, output)
    return 0


if __name__ == "__main__":
    sys.exit(main())
