#!/bin/sh
# Builds Para Send and puts it, its icons and its place in the app menu in ~/.local. Run it again to update.
set -eu
cd "$(dirname "$0")"
id=io.github.xuckless.parasend
bin="$HOME/.local/bin"
share="${XDG_DATA_HOME:-$HOME/.local/share}"

cargo install --locked --path . --root "$HOME/.local"
cargo install --locked --path ../cli --root "$HOME/.local"
mkdir -p "$share/icons" "$share/applications"
cp -R assets/linux/hicolor "$share/icons/"
# The desktop may not have ~/.local/bin on its path.
sed "s|^Exec=.*|Exec=\"$bin/para-send-app\"|" "assets/linux/$id.desktop" > "$share/applications/$id.desktop"
if command -v gtk-update-icon-cache >/dev/null; then gtk-update-icon-cache -qtf "$share/icons/hicolor" || true; fi
if command -v update-desktop-database >/dev/null; then update-desktop-database -q "$share/applications" || true; fi
echo "Installed. Open Para Send from the app menu, or run $bin/para-send-app."
