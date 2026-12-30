#!/bin/sh
# Builds Para Send and packs what install.sh installs, on a Mac or on Linux. Says where the archive is.
# TARGETS="aarch64-apple-darwin x86_64-apple-darwin" makes a Mac build for both kinds of Mac.
set -eu
cd "$(dirname "$0")/.."
out=target/package
rm -rf "$out"
new="$out/para-send"
mkdir -p "$new/bin"
cp LICENSE "$new/"
[ ! -f target/THIRD_PARTY.html ] || cp target/THIRD_PARTY.html "$new/"

if [ "$(uname -s)" = Darwin ]; then
    name=para-send-universal-apple-darwin
    targets=${TARGETS:-$(rustc -vV | sed -n 's/^host: //p')}
    programs=
    for target in $targets; do
        cargo build --release --locked -p para-send --target "$target"
        programs="$programs target/$target/release/para-send"
    done
    # shellcheck disable=SC2086 # One word for each program.
    lipo -create $programs -output "$new/bin/para-send"
    codesign --force --sign - "$new/bin/para-send"
    (cd crates/app && cargo parallax build macos --release)
    cp -R "target/parallax/macos/para-send-app/Para Send.app" "$new/"
else
    name=para-send-$(uname -m)-unknown-linux-gnu
    cargo build --release --locked -p para-send -p para-send-app
    cp target/release/para-send target/release/para-send-app "$new/bin/"
    mkdir -p "$new/share/icons" "$new/share/applications"
    cp -R crates/app/assets/linux/hicolor "$new/share/icons/"
    cp crates/app/assets/linux/*.desktop "$new/share/applications/"
fi
# Without a Mac's own extra files, which other tars show as rubbish.
COPYFILE_DISABLE=1 tar -czf "$out/$name.tar.gz" -C "$out" para-send
echo "$PWD/$out/$name.tar.gz"
