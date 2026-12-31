#!/bin/bash
# Tests install.sh against a repository of its own, signed with a throwaway
# key. It installs packages and changes pacman's settings, so run it in a
# container:
#
#   podman run --rm -v "$PWD:/src:ro" docker.io/library/archlinux:base-devel \
#     bash -c 'pacman -Syu --noconfirm python && /src/tests/linux/install.sh /src/target/arch/splitwire-*.pkg.tar.zst'
set -euo pipefail

[[ $# -eq 1 && -f $1 ]] || { echo "usage: $0 <package.pkg.tar.zst>" >&2; exit 2; }
[[ -e /run/.containerenv || -e /.dockerenv ]] || { echo "Run this in a container." >&2; exit 2; }
package=$(realpath "$1")
root=$(realpath "$(dirname "$0")/../..")
work=$(mktemp -d)
chmod 755 "$work"
trap 'kill "${server:-}" 2>/dev/null || true; rm -rf "$work"' EXIT

check() {
  local what=$1
  shift
  if "$@" >"$work/log" 2>&1; then echo "ok    $what"; else echo "FAIL  $what"; cat "$work/log"; exit 1; fi
}
# Keeps what the command said, to check why it failed.
not() { ! "$@" >"$work/refused" 2>&1; }
install_it() { bash <"$work/install.sh"; }
installed() { pacman -Q splitwire; }
publish() { PACMAN_SIGNING_KEY=$(secret "$1") "$root/packaging/arch/repository.sh" "$package" "$work/www"; }

make_key() {
  mkdir -m 700 "$work/$1"
  gpg --homedir "$work/$1" --batch --quiet --pinentry-mode loopback --passphrase '' \
    --quick-generate-key "Splitwire test $1" ed25519 sign never 2>/dev/null
}
secret() { gpg --homedir "$work/$1" --batch --armor --export-secret-keys; }
make_key good
make_key other

# install.sh with the test's address and key instead of the real ones.
gpg --homedir "$work/good" --armor --export >"$work/good.asc"
fingerprint=$(gpg --homedir "$work/good" --list-keys --with-colons | awk -F: '/^fpr/ { print $10; exit }')
sed -e "s|^repository=.*|repository=http://127.0.0.1:8787|" \
  -e "s|^fingerprint=.*|fingerprint=$fingerprint|" \
  -e "/BEGIN PGP PUBLIC KEY/,/END PGP PUBLIC KEY/ { /BEGIN PGP/r $work/good.asc
d }" "$root/install.sh" >"$work/install.sh"

pacman-key --init >/dev/null 2>&1
cp /etc/pacman.conf "$work/pacman.conf"
export INSTALLER=$work/install.sh

check "the installer fails when its repository can't be reached" not install_it
check "  and leaves pacman's settings alone" cmp -s /etc/pacman.conf "$work/pacman.conf"

check "a package signed with another key isn't published" not publish other
check "  because of the key" grep -q "isn't signed with the key in install.sh" "$work/refused"
check "one signed with the right key is" publish good
served=$work/www/$(basename "$package")
python -m http.server --bind 127.0.0.1 --directory "$work/www" 8787 >/dev/null 2>&1 &
server=$!
until (: </dev/tcp/127.0.0.1/8787) 2>/dev/null; do sleep 0.1; done

# The same size, so that only its contents give it away.
cp "$package" "$served"
printf 'tampered' | dd of="$served" bs=1 seek=1000 conv=notrunc status=none
check "a tampered package is refused" not install_it
check "  because of its contents" grep -q "corrupted package" "$work/refused"
check "  and isn't installed" not installed

cp "$package" "$served"
rm -f /var/cache/pacman/pkg/splitwire-*
check "the installer installs Splitwire" install_it
check "  which is installed" installed
check "  and runs" splitwire --version
check "  from a repository, so the system updates it" pacman -Si splitwire
check "running it again works" install_it
check "  and doesn't add the repository twice" test "$(grep -c '^\[splitwire\]' /etc/pacman.conf)" = 1
check "system updates can read the repository" pacman -Sy

echo "all passed"
