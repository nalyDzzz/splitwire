#!/bin/bash
# Installs Splitwire on Omarchy and Arch Linux:
#
#   curl -fsSL https://raw.githubusercontent.com/nalyDzzz/splitwire/main/install.sh | bash
#
# It adds Splitwire's package repository to pacman, and the key its packages
# are signed with, then installs Splitwire. After that it's updated with the
# rest of the system. Running it again is harmless.

set -euo pipefail

repository=https://github.com/nalyDzzz/splitwire/releases/latest/download
fingerprint=982AECCC111CC22618485E1F33EDB104DADD0592
key='
-----BEGIN PGP PUBLIC KEY BLOCK-----

mDMEazXPsxYJKwYBBAHaRw8BAQdAuUy8tRTwMdIkttFksprrjNuvsLSmWsOajnxv
CLVu9ci0ElNwbGl0d2lyZSByZWxlYXNlc4iQBBMWCgA4FiEEmCrszBEcwiYYSF4f
M+2xBNrdBZIFAms1z7MCGwMFCwkIBwIGFQoJCAsCBBYCAwECHgECF4AACgkQM+2x
BNrdBZIC3wD/eogWlSLGQsTKItERQ1RuqJxLDtN44gjdrtMeY30cUeUA/2jlCnKe
3ejXag43fLS50HKHLdpKo0TwtlhJ8MRevIII
=i+iF
-----END PGP PUBLIC KEY BLOCK-----
'

fail() {
  echo "$*" >&2
  exit 1
}

as_root() {
  if ((EUID == 0)); then "$@"; else sudo "$@"; fi
}

# All in a function, so a download that's cut short runs nothing.
main() {
  command -v pacman pacman-key >/dev/null ||
    fail "This installer is for Omarchy and Arch Linux. For other systems, see https://github.com/nalyDzzz/splitwire#install"
  [[ $(uname -m) == x86_64 ]] || fail "There's only a Splitwire package for x86_64 computers, and this one is $(uname -m)."

  # Not local: the trap runs after this function is gone.
  work=$(mktemp -d)
  trap 'rm -rf "$work"' EXIT

  echo "Adding Splitwire's package repository. This changes your system, so you may be asked for your password."
  echo "$key" >"$work/splitwire.asc"
  as_root pacman-key --add "$work/splitwire.asc"
  as_root pacman-key --lsign-key "$fingerprint"

  if ! grep -qx splitwire < <(pacman-conf --repo-list); then
    printf '\n[splitwire]\nSigLevel = Required DatabaseOptional\nServer = %s\n' "$repository" >"$work/repository"
    # Fetches only this repository's package list. Refreshing the others
    # without updating the system could install libraries too new for it.
    {
      awk '/^[[:space:]]*\[/ { options = /\[options\]/ } options' /etc/pacman.conf
      cat "$work/repository"
    } >"$work/pacman.conf"
    as_root pacman -Sy --config "$work/pacman.conf"
    # Last, so that a repository that can't be reached is never left behind to
    # break system updates.
    as_root tee -a /etc/pacman.conf <"$work/repository" >/dev/null
  fi

  # The script itself is on stdin, so pacman can't ask anything.
  as_root pacman -S --needed --noconfirm splitwire ||
    fail "Splitwire's repository is set up, but pacman couldn't install it. Update your system, then run: sudo pacman -S splitwire"

  echo
  echo "Splitwire is installed. Open it and choose \"Turn on the service\"."
}

main
