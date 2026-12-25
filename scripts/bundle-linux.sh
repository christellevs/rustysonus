#!/bin/sh
# Builds target/dist/RustySonus-Ubuntu.deb. Run it on the oldest Ubuntu to support, as newer ones need a newer libc.
# Needs: apt install libasound2-dev pkg-config cmake
set -e
cd "$(dirname "$0")/.."
OUT=${CARGO_TARGET_DIR:-target}
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
LIBC=$(dpkg-query -W -f '${Version}' libc6 | cut -d- -f1)
cargo build --release --locked --bin rustysonus
PKG=$(mktemp -d)
chmod 755 "$PKG"
install -Dm755 "$OUT/release/rustysonus" "$PKG/usr/bin/rustysonus"
strip "$PKG/usr/bin/rustysonus"
install -Dm644 assets/icon.png "$PKG/usr/share/icons/hicolor/256x256/apps/rustysonus.png"
install -Dm644 LICENSE "$PKG/usr/share/doc/rustysonus/copyright"
mkdir -p "$PKG/usr/share/applications" "$PKG/DEBIAN"
cat > "$PKG/usr/share/applications/rustysonus.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=RustySonus
Comment=Play music with friends over the internet
Exec=rustysonus %u
Icon=rustysonus
Categories=AudioVideo;Audio;
MimeType=x-scheme-handler/rustysonus;
StartupWMClass=rustysonus
DESKTOP
# The window libraries are loaded while running, so no tool can find them by inspecting the program.
cat > "$PKG/DEBIAN/control" <<CONTROL
Package: rustysonus
Version: $VERSION
Architecture: $(dpkg --print-architecture)
Maintainer: RustySonus <hello@marielise.dev>
Section: sound
Priority: optional
Homepage: https://rustysonus.marielise.dev
Installed-Size: $(du -sk "$PKG/usr" | cut -f1)
Depends: libc6 (>= $LIBC), libgcc-s1, libasound2t64 | libasound2, libegl1, libwayland-client0, libx11-6, libx11-xcb1, libxcursor1, libxi6, libxkbcommon0, libxkbcommon-x11-0, libxrandr2, iproute2
Recommends: mesa-vulkan-drivers, pipewire-alsa | libasound2-plugins, xdg-utils
Description: Play music with friends over the internet
 Low-delay sound between people in different places, built for bad WiFi.
CONTROL
mkdir -p target/dist
dpkg-deb --root-owner-group --build "$PKG" target/dist/RustySonus-Ubuntu.deb
