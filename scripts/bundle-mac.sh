#!/bin/sh
# Builds "target/RustySonus.app" for this computer.
# With --release: a disk image for Intel and Apple Macs in target/dist.
# SIGN_ID may name a "Developer ID Application" certificate. Without one, macOS warns people who download it.
set -e
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH" MACOSX_DEPLOYMENT_TARGET=11.0
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
APP="target/RustySonus.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
if [ "$1" = --release ]; then
  for T in aarch64-apple-darwin x86_64-apple-darwin; do
    cargo build --release --bin rustysonus --target $T
  done
  lipo -create -output "$APP/Contents/MacOS/rustysonus" target/aarch64-apple-darwin/release/rustysonus target/x86_64-apple-darwin/release/rustysonus
  strip -S -x "$APP/Contents/MacOS/rustysonus"
else
  cargo build --release --bin rustysonus
  cp target/release/rustysonus "$APP/Contents/MacOS/"
fi
cp assets/icon.icns "$APP/Contents/Resources/"
cp LICENSE "$APP/Contents/Resources/"
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleName</key><string>RustySonus</string>
<key>CFBundleIdentifier</key><string>io.github.christellevs.rustysonus</string>
<key>CFBundleExecutable</key><string>rustysonus</string>
<key>CFBundleIconFile</key><string>icon</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>$VERSION</string>
<key>CFBundleVersion</key><string>$VERSION</string>
<key>LSMinimumSystemVersion</key><string>11.0</string>
<key>NSHighResolutionCapable</key><true/>
<key>NSMicrophoneUsageDescription</key><string>So the people in your room can hear you.</string>
<key>NSLocalNetworkUsageDescription</key><string>To connect directly to people on the same network.</string>
<key>CFBundleURLTypes</key><array><dict>
<key>CFBundleURLName</key><string>RustySonus invite</string>
<key>CFBundleURLSchemes</key><array><string>rustysonus</string></array>
</dict></array>
</dict></plist>
PLIST
codesign --force --sign "${SIGN_ID:--}" "$APP"
echo "$APP"
if [ "$1" = --release ]; then
  STAGE=$(mktemp -d)
  cp -R "$APP" "$STAGE/"
  ln -s /Applications "$STAGE/Applications"
  mkdir -p target/dist
  hdiutil create -quiet -ov -format UDZO -volname "RustySonus" -srcfolder "$STAGE" target/dist/RustySonus-Mac.dmg
  rm -rf "$STAGE"
  echo target/dist/RustySonus-Mac.dmg
fi
