#!/bin/sh
# Runs e2e.py against a built Arch package, in a throwaway container with its
# own systemd and network, so this computer's routes stay as they are.
#
#   sudo tests/linux/run.sh target/arch/splitwire-*.pkg.tar.zst [tests...]
#
# Needs Docker as root, or Podman with DOCKER=podman (rootless won't do), and
# a kernel with WireGuard and nftables.
set -eu

[ $# -ge 1 ] && [ -f "$1" ] || { echo "usage: $0 <package.pkg.tar.zst> [tests...]" >&2; exit 2; }
package=$(realpath "$1")
shift
tests=$(cd "$(dirname "$0")" && pwd)
docker=${DOCKER:-docker}

# A container can't load kernel modules itself.
modprobe -a wireguard tun nf_tables nft_ct nft_socket nft_reject_inet

container=$("$docker" run --detach --privileged --cgroupns=private --tmpfs /run --tmpfs /tmp \
  --volume "$package:/package/$(basename "$package"):ro" --volume "$tests:/tests:ro" \
  docker.io/library/archlinux:latest /usr/lib/systemd/systemd)
trap '"$docker" rm --force "$container" >/dev/null' EXIT

"$docker" exec "$container" sh -ec '
  pacman -Syu --noconfirm --needed python wireguard-tools dnsmasq bind iproute2 nftables >/dev/null
  pacman -U --noconfirm /package/* >/dev/null
  until systemctl is-system-running 2>/dev/null | grep -qE "running|degraded"; do sleep 0.2; done
  # Docker mounts this file from outside. The tests point it at the test network.
  umount /etc/resolv.conf 2>/dev/null || true
  systemctl enable --now splitwire.service'
"$docker" exec "$container" python3 -u /tests/e2e.py "$@"
