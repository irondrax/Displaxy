#!/bin/sh
# Installiert Displaxy unter DESTDIR/PREFIX (für .rpm und Arch-Paket).
#   install-files.sh <destdir> [prefix] [bindir]
set -eu
DESTDIR=${1:?Zielordner fehlt}
PREFIX=${2:-/usr}
BIN=${3:-target/release}
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
L="$ROOT/packaging/linux"
APP=io.github.irondrax.Displaxy

install -Dm755 "$ROOT/$BIN/displaxyd" "$DESTDIR$PREFIX/bin/displaxyd"
install -Dm755 "$ROOT/$BIN/displaxy-settings" "$DESTDIR$PREFIX/bin/displaxy-settings"
install -Dm644 "$L/$APP.desktop" "$DESTDIR$PREFIX/share/applications/$APP.desktop"
install -Dm644 "$L/displaxyd.desktop" "$DESTDIR/etc/xdg/autostart/displaxyd.desktop"
install -Dm644 "$L/60-displaxy-i2c.rules" "$DESTDIR$PREFIX/lib/udev/rules.d/60-displaxy-i2c.rules"
install -Dm644 "$L/displaxy-modules.conf" "$DESTDIR$PREFIX/lib/modules-load.d/displaxy.conf"
for n in 16 24 32 48 64 128 256; do
  install -Dm644 "$ROOT/res/linux/displaxy-$n.png" \
    "$DESTDIR$PREFIX/share/icons/hicolor/${n}x${n}/apps/$APP.png"
done
install -Dm755 "$L/post-install.sh" "$DESTDIR$PREFIX/share/displaxy/post-install.sh"
