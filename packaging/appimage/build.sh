#!/bin/sh
# Build Stickmen as an AppImage: dist/Stickmen-<version>-x86_64.AppImage
#
# The binaries are linked against glibc 2.35 with cargo-zigbuild (needs `zig`
# and `cargo install cargo-zigbuild`), so the AppImage runs on any distro
# recent enough for Plasma 6. Everything else (Wayland, EGL, xkbcommon) is
# loaded from the system at runtime.
#
# Needs appimagetool (https://github.com/AppImage/appimagetool). If it isn't
# on PATH, set APPIMAGETOOL=/path/to/appimagetool-x86_64.AppImage.
set -e
cd "$(dirname "$0")/../.."
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
TARGET=x86_64-unknown-linux-gnu
GLIBC=2.35
TOOL="${APPIMAGETOOL:-$(command -v appimagetool || true)}"
if [ -z "$TOOL" ]; then
    echo "appimagetool not found: install it or set APPIMAGETOOL=/path/to/appimagetool-x86_64.AppImage" >&2
    exit 1
fi

cargo zigbuild --release --target "$TARGET.$GLIBC"

APPDIR=target/appimage/Stickmen.AppDir
rm -rf "$APPDIR"
mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/share/applications" "$APPDIR/usr/share/icons/hicolor/scalable/apps" \
         "$APPDIR/usr/share/icons/hicolor/256x256/apps"
for b in stickmen-rs stickmen-rs-settings stickmen-rs-notepad; do
    install -m755 "target/$TARGET/release/$b" "$APPDIR/usr/bin/$b"
    strip "$APPDIR/usr/bin/$b"
done
cat > "$APPDIR/usr/share/applications/stickmen.desktop" <<DESK
[Desktop Entry]
Type=Application
Name=Stickmen
Comment=Stick figures that live on your desktop
Exec=stickmen-rs
Icon=stickmen
Terminal=false
Categories=Game;Amusement;
DESK
cp icons/stickmen.svg "$APPDIR/usr/share/icons/hicolor/scalable/apps/stickmen.svg"
cp icons/stickmen-256.png "$APPDIR/usr/share/icons/hicolor/256x256/apps/stickmen.png"
ln -sf usr/share/applications/stickmen.desktop "$APPDIR/stickmen.desktop"
# the AppImage's own icon must be a PNG (file managers and thumbnailers read it)
ln -sf usr/share/icons/hicolor/256x256/apps/stickmen.png "$APPDIR/stickmen.png"
ln -sf stickmen.png "$APPDIR/.DirIcon"
cat > "$APPDIR/AppRun" <<'RUN'
#!/bin/sh
HERE="$(dirname "$(readlink -f "$0")")"
exec "$HERE/usr/bin/stickmen-rs" "$@"
RUN
chmod +x "$APPDIR/AppRun"

mkdir -p dist
OUT="dist/Stickmen-$VERSION-x86_64.AppImage"
ARCH=x86_64 "$TOOL" --appimage-extract-and-run --no-appstream "$APPDIR" "$OUT"
echo "Built $OUT"
