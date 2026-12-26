#!/bin/sh
# Builds the Rust side for whatever Xcode is building for.
set -e
cd "$SRCROOT/../.."
if [ "$PLATFORM_NAME" = iphonesimulator ]; then TARGET=aarch64-apple-ios-sim; else TARGET=aarch64-apple-ios; fi
# Xcode's own variables make CMake lose its settings halfway, so the Rust build gets a clean environment.
env -i HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" DEVELOPER_DIR="$DEVELOPER_DIR" \
  PATH="$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin" \
  IPHONEOS_DEPLOYMENT_TARGET="$IPHONEOS_DEPLOYMENT_TARGET" CARGO_TARGET_DIR=target/phones-ios \
  cargo rustc --release --locked -p rustysonus-phone --target "$TARGET" --crate-type staticlib
mkdir -p "$BUILT_PRODUCTS_DIR"
cp "target/phones-ios/$TARGET/release/librustysonus_phone.a" "$BUILT_PRODUCTS_DIR/"
