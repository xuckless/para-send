#!/bin/sh
# Puts the newest Para Send on this Mac or Linux PC, for this user only, and checks what it downloaded. Run it again to
# update.
#   sh install.sh --uninstall     takes it away again; what you received, your settings and pairings stay
#   PARA_SEND_NO_MODIFY_PATH=1    leaves your shell's startup files alone
#   PARA_SEND_ARCHIVE=<file>      installs an archive that is already here, such as one from scripts/package.sh
set -eu

bin="$HOME/.local/bin"
share="${XDG_DATA_HOME:-$HOME/.local/share}"
id=io.github.xuckless.parasend
begin="# >>> para-send >>>"
end="# <<< para-send <<<"

die() {
    echo "$1" >&2
    exit 1
}

# The startup files of the shells in use, or the usual one when there is none yet.
startup_files() {
    found=
    for file in "$HOME/.zshrc" "$HOME/.bashrc" "$HOME/.bash_profile" "$HOME/.profile"; do
        [ ! -f "$file" ] || found="$found$file
"
    done
    [ ! -d "$HOME/.config/fish" ] || found="$found$HOME/.config/fish/conf.d/para-send.fish
"
    [ -n "$found" ] || case "${SHELL:-}" in
        */zsh) found="$HOME/.zshrc" ;;
        *) found="$HOME/.profile" ;;
    esac
    echo "$found"
}

add_to_path() {
    startup_files | while read -r file; do
        [ -n "$file" ] || continue
        if [ -f "$file" ] && grep -qF "$begin" "$file"; then continue; fi
        case "$file" in
            *.fish) line="fish_add_path -g \"$bin\"" ;;
            *) line="export PATH=\"$bin:\$PATH\"" ;;
        esac
        mkdir -p "${file%/*}"
        # A last line without an end would run into ours.
        if [ -f "$file" ] && [ -n "$(tail -c 1 "$file")" ]; then echo >> "$file"; fi
        printf '%s\n%s\n%s\n' "$begin" "$line" "$end" >> "$file"
        echo "Added $bin to PATH in $file."
    done
}

uninstall() {
    rm -f "$bin/para-send" "$bin/para-send-app" "$share/applications/$id.desktop"
    [ ! -d "$share/icons/hicolor" ] || find "$share/icons/hicolor" -name "$id*" -exec rm -f {} +
    # What "start at login" leaves.
    rm -f "$HOME/.config/autostart/Para Send.desktop" "$HOME/Library/LaunchAgents/Para Send.plist"
    if [ "$(uname -s)" = Darwin ]; then rm -rf "/Applications/Para Send.app" "$HOME/Applications/Para Send.app"; fi
    startup_files | while read -r file; do
        if [ ! -f "$file" ] || ! grep -qF "$begin" "$file"; then continue; fi
        kept=$(mktemp)
        awk -v from="$begin" -v to="$end" '$0 == from { cut = 1 } !cut { print } $0 == to { cut = 0 }' "$file" > "$kept"
        # Written into it, as it may be a link to where the person keeps theirs.
        cat "$kept" > "$file"
        rm -f "$kept"
        # The one for fish held nothing else.
        case "$file" in */para-send.fish) [ -s "$file" ] || rm -f "$file" ;; esac
    done
    echo "Para Send is gone. What you received is still there, and so are its settings."
}

# In functions, so that half a download of this script does nothing.
main() {
    case "${1:-}" in
        --uninstall) uninstall; return ;;
        "") ;;
        *) die "Unknown option $1." ;;
    esac
    machine=$(uname -m)
    # A program made for Intel is told that every Mac is one.
    [ "$(sysctl -n hw.optional.arm64 2>/dev/null)" != 1 ] || machine=arm64
    case "$(uname -s) $machine" in
        "Darwin arm64") name=para-send-aarch64-apple-darwin.tar.gz ;;
        "Darwin x86_64") name=para-send-x86_64-apple-darwin.tar.gz ;;
        "Linux x86_64") name=para-send-x86_64-unknown-linux-gnu.tar.gz ;;
        "Linux aarch64") name=para-send-aarch64-unknown-linux-gnu.tar.gz ;;
        *) die "There is no download for this computer. To build Para Send: https://github.com/xuckless/para-send#build" ;;
    esac
    temp=$(mktemp -d)
    trap 'rm -rf "$temp"' EXIT

    archive=${PARA_SEND_ARCHIVE:-}
    if [ -z "$archive" ]; then
        archive="$temp/$name"
        from=https://github.com/xuckless/para-send/releases/latest/download
        echo "Downloading Para Send..."
        curl -fsSL --proto '=https' "$from/$name" -o "$archive" || die "The download failed. Try again."
        curl -fsSL --proto '=https' "$from/SHA256SUMS" -o "$temp/sums" || die "The download failed. Try again."
        expected=$(awk -v name="$name" '$2 == name { print $1 }' "$temp/sums")
        found=$(if command -v sha256sum >/dev/null; then sha256sum "$archive"; else shasum -a 256 "$archive"; fi | cut -d' ' -f1)
        [ -n "$expected" ] && [ "$expected" = "$found" ] || die "The download is damaged. Nothing was installed. Try again."
    fi
    tar -xzf "$archive" -C "$temp"
    new="$temp/para-send"

    mkdir -p "$bin"
    if [ "$(uname -s)" = Darwin ]; then
        apps=/Applications
        [ -w "$apps" ] || apps="$HOME/Applications"
        mkdir -p "$apps"
        # Copied first, as the old one should be gone only once the new one is all there.
        rm -rf "$apps/.Para Send.new"
        cp -R "$new/Para Send.app" "$apps/.Para Send.new"
        rm -rf "$apps/Para Send.app"
        mv "$apps/.Para Send.new" "$apps/Para Send.app"
        opens="Open Para Send from $apps."
    else
        mkdir -p "$share/applications"
        cp -R "$new/share/icons" "$share/"
        # The desktop may not have ~/.local/bin on its path.
        sed "s|^Exec=.*|Exec=\"$bin/para-send-app\"|" "$new/share/applications/$id.desktop" > "$share/applications/$id.desktop"
        if command -v gtk-update-icon-cache >/dev/null; then gtk-update-icon-cache -qtf "$share/icons/hicolor" || true; fi
        if command -v update-desktop-database >/dev/null; then update-desktop-database -q "$share/applications" || true; fi
        opens="Open Para Send from the app menu."
    fi
    # Moved into place: a program that is running can't be written over.
    for program in "$new"/bin/*; do
        cp "$program" "$bin/.new-para-send"
        mv "$bin/.new-para-send" "$bin/${program##*/}"
    done

    "$bin/para-send" --version >/dev/null || die "Installed, but it doesn't run here. This system may be too old for it."
    if [ "$(uname -s)" = Linux ]; then
        missing=$(ldd "$bin/para-send-app" | awk '/not found/ { print $1 }' | tr '\n' ' ')
        [ -z "$missing" ] || echo "The app also needs these from your package manager: $missing"
    fi
    echo "Installed $("$bin/para-send" --version). $opens"
    if pgrep -x para-send-app >/dev/null 2>&1; then echo "It is running: quit it and open it again to use the new one."; fi
    case ":$PATH:" in
        *":$bin:"*) ;;
        *)
            [ -n "${PARA_SEND_NO_MODIFY_PATH:-}" ] || add_to_path
            echo "The para-send command works in a new terminal."
            ;;
    esac
}

main "$@"
