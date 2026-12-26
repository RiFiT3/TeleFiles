#!/usr/bin/env bash
set -euo pipefail

# Build a Debian/Ubuntu .deb package for TeleFiles (x86_64/amd64).
# Android packaging is intentionally excluded.

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
VERSION="$(grep '^version = ' "$ROOT/Cargo.toml" | head -n1 | cut -d'"' -f2)"
ARCH="${DEB_ARCH:-amd64}"
PKG_DIR="$ROOT/target/debian/telefiles_${VERSION}_${ARCH}"

echo "Building TeleFiles v${VERSION} release binary..."
cargo build --release --manifest-path "$ROOT/Cargo.toml" --bin telefiles

rm -rf "$PKG_DIR"
mkdir -p \
  "$PKG_DIR/DEBIAN" \
  "$PKG_DIR/usr/bin" \
  "$PKG_DIR/usr/share/applications" \
  "$PKG_DIR/usr/share/icons/hicolor/scalable/apps" \
  "$PKG_DIR/usr/share/doc/telefiles"

for sz in 16 24 32 48 64 128 256 512; do
  mkdir -p "$PKG_DIR/usr/share/icons/hicolor/${sz}x${sz}/apps"
  cp "$ROOT/assets/icons/telefiles-${sz}.png" \
     "$PKG_DIR/usr/share/icons/hicolor/${sz}x${sz}/apps/telefiles.png"
done

install -m 0755 "$ROOT/target/release/telefiles" "$PKG_DIR/usr/bin/telefiles"
install -m 0644 "$ROOT/packaging/linux/telefiles.desktop" "$PKG_DIR/usr/share/applications/telefiles.desktop"
install -m 0644 "$ROOT/assets/icons/telefiles.svg" "$PKG_DIR/usr/share/icons/hicolor/scalable/apps/telefiles.svg"
install -m 0644 "$ROOT/LICENSE" "$PKG_DIR/usr/share/doc/telefiles/LICENSE"
install -m 0644 "$ROOT/THIRD-PARTY-NOTICES.md" "$PKG_DIR/usr/share/doc/telefiles/THIRD-PARTY-NOTICES.md"

cat > "$PKG_DIR/DEBIAN/control" <<EOF
Package: telefiles
Version: ${VERSION}
Section: utils
Priority: optional
Architecture: ${ARCH}
Maintainer: RiFiT3 <https://github.com/RiFiT3/TeleFiles>
Depends: libasound2t64 | libasound2
Recommends: rclone, fuse3, ffmpeg, vlc
Description: Fast native Rust desktop client for Telegram-backed files and Google Drive
 TeleFiles is an independent, Rust-native desktop file manager using Iced.
 It supports TeleDrive-compatible Telegram drives, AES-256-GCM encryption,
 Google Drive delta sync with loopback OAuth, SOCKS5/HTTP/MTProto proxies,
 embedded media playback with subtitles, Chromecast/DLNA casting, folder sync,
 offline files, and optional rclone system-drive mounting.
EOF

cat > "$PKG_DIR/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
  gtk-update-icon-cache -f -t /usr/share/icons/hicolor >/dev/null 2>&1 || true
fi
if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database -q /usr/share/applications >/dev/null 2>&1 || true
fi
EOF
chmod 0755 "$PKG_DIR/DEBIAN/postinst"

cat > "$PKG_DIR/DEBIAN/postrm" <<'EOF'
#!/bin/sh
set -e
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
  gtk-update-icon-cache -f -t /usr/share/icons/hicolor >/dev/null 2>&1 || true
fi
if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database -q /usr/share/applications >/dev/null 2>&1 || true
fi
EOF
chmod 0755 "$PKG_DIR/DEBIAN/postrm"

mkdir -p "$ROOT/target/debian"
dpkg-deb --build "$PKG_DIR"
echo "Built package: ${PKG_DIR}.deb"
