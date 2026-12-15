#!/bin/sh
# Adds Stickmen to the application menu (no root needed). Run again after moving the folder.
set -e
DIR="$(cd "$(dirname "$0")" && pwd)"
mkdir -p "$HOME/.local/share/applications" "$HOME/.local/share/icons/hicolor/scalable/apps"
cp "$DIR/icons/stickmen.svg" "$HOME/.local/share/icons/hicolor/scalable/apps/stickmen.svg"
cat > "$HOME/.local/share/applications/stickmen.desktop" <<DESK
[Desktop Entry]
Type=Application
Name=Stickmen
GenericName=Desktop stick figures
Comment=Stick figures that live on your desktop
Exec=/usr/bin/python3 $DIR/stickmen.py
Icon=stickmen
Terminal=false
Categories=Game;Amusement;
Keywords=stick;figure;desktop;pet;
DESK
command -v kbuildsycoca6 >/dev/null && kbuildsycoca6 >/dev/null 2>&1 || true
echo "Installed: look for 'Stickmen' in the app launcher."
