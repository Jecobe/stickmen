#!/bin/sh
# Build Stickmen (Rust) and add it to the app launcher.
set -e
cd "$(dirname "$0")"
cargo build --release
BIN="$PWD/target/release/stickmen-rs"
APPS="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
mkdir -p "$APPS"
cat > "$APPS/stickmen.desktop" <<DESK
[Desktop Entry]
Type=Application
Name=Stickmen
Comment=Stick figures that live on your desktop
Exec=$BIN
Icon=stickmen
Terminal=false
Categories=Game;Amusement;
DESK
ICONS="${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor/scalable/apps"
mkdir -p "$ICONS"
cp icons/stickmen.svg "$ICONS/stickmen.svg"
echo "Installed: $APPS/stickmen.desktop -> $BIN"
