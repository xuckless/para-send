#!/bin/sh
# Builds Para Send and packs what install.sh installs, on a Mac or on Linux. Says where the archive is.
# It is for the kind of computer it runs on.
set -eu
cd "$(dirname "$0")/.."
out=target/package
rm -rf "$out"
new="$out/para-send"
mkdir -p "$new/bin"
cp LICENSE "$new/"
[ ! -f target/THIRD_PARTY.html ] || cp target/THIRD_PARTY.html "$new/"

if [ "$(uname -s)" = Darwin ]; then
    name=para-send-$(rustc -vV | sed -n 's/^host: //p')
    cargo build --release --locked -p para-send
    cp target/release/para-send "$new/bin/"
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
