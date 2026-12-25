#!/bin/sh
# Builds "target/RustySonus.app" for this computer.
# With --release: a disk image for Intel and Apple Macs in target/dist.
# SIGN_ID may name a "Developer ID Application" certificate. Without one, macOS warns people who download it.
# NOTARY_KEY (path to the .p8), NOTARY_KEY_ID and NOTARY_ISSUER also have Apple approve the disk image.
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
# Apple only approves apps with the hardened runtime, which blocks the microphone without the entitlement.
codesign --force --options runtime --entitlements assets/mac.entitlements ${SIGN_ID:+--timestamp} --sign "${SIGN_ID:--}" "$APP"
echo "$APP"
if [ "$1" = --release ]; then
  STAGE=$(mktemp -d)
  cp -R "$APP" "$STAGE/"
  ln -s /Applications "$STAGE/Applications"
  mkdir -p target/dist
  hdiutil create -quiet -ov -format UDZO -volname "RustySonus" -srcfolder "$STAGE" target/dist/RustySonus-Mac.dmg
  rm -rf "$STAGE"
  if [ -n "$SIGN_ID" ]; then
    codesign --force --timestamp --sign "$SIGN_ID" target/dist/RustySonus-Mac.dmg
  fi
  if [ -n "$NOTARY_KEY" ]; then
    xcrun notarytool submit target/dist/RustySonus-Mac.dmg --key "$NOTARY_KEY" --key-id "$NOTARY_KEY_ID" --issuer "$NOTARY_ISSUER" --wait --timeout 30m
    # Fails when Apple refused the image, which stops the release.
    xcrun stapler staple target/dist/RustySonus-Mac.dmg
    spctl --assess --type open --context context:primary-signature --verbose target/dist/RustySonus-Mac.dmg
  fi
  echo target/dist/RustySonus-Mac.dmg
fi
