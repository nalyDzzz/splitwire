#!/bin/sh
# Puts a finished build where Linux expects it. Packages stage into a folder:
#   packaging/linux/install.sh "$pkgdir"
# On a distribution without a package, install directly (as root), then run
# `systemctl daemon-reload`:
#   packaging/linux/install.sh /
#
# Build first: `pnpm build` on Arch, or see build() in packaging/arch/PKGBUILD.
set -eu

[ $# -eq 1 ] || { echo "usage: $0 <destination root>" >&2; exit 2; }
dest=${1%/}
root=$(cd "$(dirname "$0")/../.." && pwd)
built=${CARGO_TARGET_DIR:-$root/target}/release
icons=$root/apps/desktop/src-tauri/icons
here=$root/packaging/linux

install -Dm755 "$built/splitwire" "$dest/usr/bin/splitwire"
# These paths are also in the unit, the polkit policy and consts.rs.
install -Dm755 "$built/splitwire-service" "$dest/usr/lib/splitwire/splitwire-service"
install -Dm755 "$root/vendor/sing-box/sing-box" "$dest/usr/lib/splitwire/sing-box"
install -Dm644 "$here/splitwire.service" "$dest/usr/lib/systemd/system/splitwire.service"
install -Dm644 "$here/dev.splitwire.service.policy" "$dest/usr/share/polkit-1/actions/dev.splitwire.service.policy"

install -Dm644 "$here/splitwire.desktop" "$dest/usr/share/applications/splitwire.desktop"
for size in 32x32 64x64 128x128; do
  install -Dm644 "$icons/$size.png" "$dest/usr/share/icons/hicolor/$size/apps/splitwire.png"
done
install -Dm644 "$icons/128x128@2x.png" "$dest/usr/share/icons/hicolor/256x256/apps/splitwire.png"
install -Dm644 "$icons/app-icon.svg" "$dest/usr/share/icons/hicolor/scalable/apps/splitwire.svg"

install -Dm644 "$root/LICENSE" "$dest/usr/share/licenses/splitwire/LICENSE"
install -Dm644 "$root/vendor/sing-box/LICENSE" "$dest/usr/share/licenses/splitwire/sing-box-LICENSE"
