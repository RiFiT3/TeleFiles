#!/usr/bin/env bash
set -euo pipefail

# Build a portable Linux AppImage for TeleFiles (x86_64).
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
VERSION="$(grep '^version = ' "$ROOT/Cargo.toml" | head -n1 | cut -d'"' -f2)"
APPDIR="$ROOT/target/appimage/TeleFiles.AppDir"
OUT_DIR="$ROOT/target/appimage"
APPIMAGE_PATH="$OUT_DIR/TeleFiles-${VERSION}-x86_64.AppImage"

echo "Building TeleFiles v${VERSION} release binary..."
cargo build --release --manifest-path "$ROOT/Cargo.toml" --bin telefiles

rm -rf "$APPDIR"
mkdir -p \
  "$APPDIR/usr/bin" \
  "$APPDIR/usr/share/applications" \
  "$APPDIR/usr/share/icons/hicolor/256x256/apps" \
  "$APPDIR/usr/share/doc/telefiles"

install -m 0755 "$ROOT/target/release/telefiles" "$APPDIR/usr/bin/telefiles"
install -m 0644 "$ROOT/packaging/linux/telefiles.desktop" "$APPDIR/telefiles.desktop"
install -m 0644 "$ROOT/packaging/linux/telefiles.desktop" "$APPDIR/usr/share/applications/telefiles.desktop"
install -m 0644 "$ROOT/assets/icons/telefiles-256.png" "$APPDIR/telefiles.png"
install -m 0644 "$ROOT/assets/icons/telefiles-256.png" "$APPDIR/usr/share/icons/hicolor/256x256/apps/telefiles.png"
ln -sf "telefiles.png" "$APPDIR/.DirIcon"
install -m 0644 "$ROOT/LICENSE" "$APPDIR/usr/share/doc/telefiles/LICENSE"
install -m 0644 "$ROOT/THIRD-PARTY-NOTICES.md" "$APPDIR/usr/share/doc/telefiles/THIRD-PARTY-NOTICES.md"

cat > "$APPDIR/AppRun" <<'EOF'
#!/usr/bin/env bash
HERE="$(dirname "$(readlink -f "$0")")"
exec "$HERE/usr/bin/telefiles" "$@"
EOF
chmod +x "$APPDIR/AppRun"

if command -v appimagetool >/dev/null 2>&1; then
  TOOL="$(command -v appimagetool)"
elif [[ -x "$OUT_DIR/appimagetool-x86_64.AppImage" ]]; then
  TOOL="$OUT_DIR/appimagetool-x86_64.AppImage"
else
  echo "appimagetool not found; AppDir prepared at $APPDIR" >&2
  echo "Install appimagetool or run this script inside CI (.github/workflows/release.yml)." >&2
  exit 1
fi

ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 "$TOOL" "$APPDIR" "$APPIMAGE_PATH"
echo "Built AppImage: $APPIMAGE_PATH"
