#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

need() {
  command -v "$1" >/dev/null 2>&1 || {
    echo "localtex: missing '$1'" >&2
    exit 1
  }
}

need tar
need install
need dpkg-deb
need mksquashfs
need sha256sum

VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
test -n "$VERSION"
ARCH="$(uname -m)"
case "$ARCH" in
  x86_64)
    PACKAGE_ARCH=x86_64
    DEB_ARCH=amd64
    RUNTIME_SHA256=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d
    ;;
  aarch64)
    PACKAGE_ARCH=arm64
    DEB_ARCH=arm64
    RUNTIME_SHA256=00cbdfcf917cc6c0ff6d3347d59e0ca1f7f45a6df1a428a0d6d8a78664d87444
    ;;
  *)
    echo "localtex: unsupported arch $ARCH" >&2
    exit 1
    ;;
esac

OUT="${LOCALTEX_BUNDLE_OUT:-$ROOT/dist}"
BIN="${LOCALTEX_BUNDLE_BIN:-$ROOT/target/release/localtex}"
PACKAGE="LocalTeX-v${VERSION}-Linux-${PACKAGE_ARCH}"
PORTABLE="$PACKAGE-Portable"
mkdir -p "$OUT"

if [[ "${LOCALTEX_SKIP_BUILD:-}" != "1" ]]; then
  cargo build --locked --release --bin localtex
fi
test -x "$BIN" || {
  echo "localtex: missing $BIN" >&2
  exit 1
}

STAGE="$(mktemp -d)"
trap 'rm -rf -- "$STAGE"' EXIT
PREFIX="$STAGE/$PORTABLE"

install_app_tree() {
  local dest="$1"
  install -Dm755 "$BIN" "$dest/bin/localtex"
  install -Dm644 "$ROOT/resources/linux/com.localtex.app.desktop" \
    "$dest/share/applications/com.localtex.app.desktop"
  install -Dm644 "$ROOT/assets/icon.svg" \
    "$dest/share/icons/hicolor/scalable/apps/com.localtex.app.svg"
}

install_app_tree "$PREFIX"
install -Dm644 "$ROOT/LICENSE" "$PREFIX/share/licenses/localtex/LICENSE"

ARCHIVE="$OUT/$PORTABLE.tar.gz"
tar -C "$STAGE" -cf - "$PORTABLE" | gzip -9 > "$ARCHIVE"
echo "localtex: wrote $ARCHIVE"

DEB_ROOT="$STAGE/deb"
install_app_tree "$DEB_ROOT/usr"
install -Dm644 "$ROOT/LICENSE" "$DEB_ROOT/usr/share/doc/localtex/copyright"
install -Dm755 "$ROOT/resources/linux/preinst" "$DEB_ROOT/DEBIAN/preinst"

SIZE_KB="$(du -sk "$DEB_ROOT" | awk '{print $1}')"
cat >"$DEB_ROOT/DEBIAN/control" <<EOF
Package: localtex
Version: ${VERSION}
Section: graphics
Priority: optional
Architecture: ${DEB_ARCH}
Installed-Size: ${SIZE_KB}
Maintainer: Yan Tang
Homepage: https://github.com/kenanking/LocalTeX
Depends: libc6 (>= 2.39), libgcc-s1, libstdc++6, libegl1, libgbm1, libpipewire-0.3-0t64, libxkbcommon0, libxkbcommon-x11-0, libxcb1, libxcb-xkb1, libvulkan1, libx11-6, libfontconfig1
Description: Offline screenshot OCR to TeX and Markdown
 LocalTeX snips the screen and recognizes mixed text and formulas on-device.
 Download the screenshot and handwriting models separately in Settings.
EOF

DEB="$OUT/$PACKAGE.deb"
dpkg-deb -Zxz -z6 --root-owner-group --build "$DEB_ROOT" "$DEB"
echo "localtex: wrote $DEB"

RUNTIME_VERSION=20251108
RUNTIME="$ROOT/target/appimage/$RUNTIME_VERSION/runtime-$ARCH"
if [[ ! -f "$RUNTIME" ]] || ! echo "$RUNTIME_SHA256  $RUNTIME" | sha256sum --check --status; then
  need curl
  curl --fail --location --silent --show-error --retry 3 --proto '=https' \
    "https://github.com/AppImage/type2-runtime/releases/download/$RUNTIME_VERSION/runtime-$ARCH" \
    --output "$STAGE/runtime"
  echo "$RUNTIME_SHA256  $STAGE/runtime" | sha256sum --check
  install -Dm644 "$STAGE/runtime" "$RUNTIME"
fi

APPDIR="$STAGE/LocalTeX.AppDir"
mkdir "$APPDIR"
mv "$PREFIX" "$APPDIR/usr"
install -Dm644 "$ROOT/resources/linux/appimage-runtime.LICENSE" \
  "$APPDIR/usr/share/licenses/appimage-runtime/LICENSE"
ln -s usr/bin/localtex "$APPDIR/AppRun"
ln -s usr/share/applications/com.localtex.app.desktop "$APPDIR/com.localtex.app.desktop"
ln -s usr/share/icons/hicolor/scalable/apps/com.localtex.app.svg "$APPDIR/com.localtex.app.svg"
ln -s com.localtex.app.svg "$APPDIR/.DirIcon"
mksquashfs "$APPDIR" "$STAGE/app.squashfs" -noappend -all-root -no-progress -comp zstd -Xcompression-level 19
APPIMAGE="$OUT/$PACKAGE.AppImage"
cat "$RUNTIME" "$STAGE/app.squashfs" > "$APPIMAGE"
chmod +x "$APPIMAGE"
echo "localtex: wrote $APPIMAGE"
